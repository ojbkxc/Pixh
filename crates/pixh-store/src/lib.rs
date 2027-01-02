//! PIXH's sole native catalog journal: original core transitions and private
//! profile custody, durable SQLite request receipts, no provider/tool execution.
use pixh_core::{
    Command, Error as CoreError, Intent, ResultId, ReviewId, RunId, RunKey, RunPhase, Workspace,
    WorkspaceEpoch, WorkspaceId,
};
use pixh_host::HostProfile;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt,
    fs::{self, OpenOptions},
    io,
    num::NonZeroU64,
    path::Path,
    time::Duration,
};

const DB: &str = "catalog-v2.sqlite3";
const APP_ID: i64 = 0x50495848;
const VERSION: i64 = 2;
const BODY_VERSION: i64 = 3;
const TEAM_VERSION: i64 = 4;
#[cfg(any(test, feature = "team-execution-rehearsal"))]
const TEAM_QUEUE_VERSION: i64 = 5;
#[cfg(feature = "tool-execution-rehearsal")]
const TOOL_FIXTURE_VERSION: i64 = 6;
#[cfg(feature = "project-tool-product")]
const PRODUCT_TOOL_VERSION: i64 = 7;
#[cfg(feature = "provider-protocol-journal")]
const PROTOCOL_MODEL_VERSION: i64 = 8;
#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMode {
    Ordinary,
    #[cfg(feature = "provider-protocol-journal")]
    ProtocolModel,
    Body,
    Team,
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamQueue,
    #[cfg(feature = "tool-execution-rehearsal")]
    ToolFixture,
    #[cfg(any(
        all(test, feature = "project-tool-product"),
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
        all(target_os = "linux", feature = "project-storage-migration")
    ))]
    ProjectToolProduct,
    #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
    ProjectStorageReadonly,
}
#[derive(Clone, Copy)]
enum SchemaMigrationAuthority {
    Existing,
    #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
    ExplicitV5Project,
}
fn has_team_schema(version: i64) -> bool {
    #[cfg(feature = "project-tool-product")]
    if version == PRODUCT_TOOL_VERSION {
        return true;
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    if version == TOOL_FIXTURE_VERSION {
        return true;
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    if version == TEAM_QUEUE_VERSION {
        return true;
    }
    version == TEAM_VERSION
}
#[cfg(any(test, feature = "team-execution-rehearsal"))]
fn has_team_queue_schema(version: i64) -> bool {
    #[cfg(feature = "project-tool-product")]
    if version == PRODUCT_TOOL_VERSION {
        return true;
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    if version == TOOL_FIXTURE_VERSION {
        return true;
    }
    version == TEAM_QUEUE_VERSION
}
fn has_body_schema(version: i64) -> bool {
    #[cfg(feature = "provider-protocol-journal")]
    if version == PROTOCOL_MODEL_VERSION {
        return true;
    }
    version == BODY_VERSION || has_team_schema(version)
}
fn known_schema(version: i64) -> bool {
    version == VERSION || has_body_schema(version)
}
const MAX_ENTRIES: u64 = 16_384;
const MAX_DB_BYTES: u64 = 32 * 1024 * 1024;
const MAX_WORKSPACES: usize = 1000;
const MAX_RUNS: usize = 10_000;
const MAX_REV: u64 = 9_007_199_254_740_991;
const MAX_RECORD: usize = 2048;
const CMD_BYTES: usize = 41;
const META: &str = "CREATE TABLE catalog_meta (singleton INTEGER PRIMARY KEY CHECK(singleton=1), revision INTEGER NOT NULL CHECK(revision>=0), entries INTEGER NOT NULL CHECK(entries>=0), head BLOB NOT NULL CHECK(length(head)=32)) STRICT";
const JOURNAL: &str = "CREATE TABLE request_journal (seq INTEGER PRIMARY KEY CHECK(seq>0), request_id TEXT NOT NULL UNIQUE, prior_revision INTEGER NOT NULL CHECK(prior_revision>=0), committed_revision INTEGER NOT NULL CHECK(committed_revision>=0), changed INTEGER NOT NULL CHECK(changed IN (0,1)), payload BLOB NOT NULL CHECK(length(payload)>0 AND length(payload)<=2048), digest BLOB NOT NULL CHECK(length(digest)=32)) STRICT";
const BODY_TABLE: &str = "CREATE TABLE transcript_body (request_id TEXT PRIMARY KEY REFERENCES request_journal(request_id) DEFERRABLE INITIALLY DEFERRED, body BLOB NOT NULL CHECK(length(body)>0 AND length(body)<=262144)) STRICT";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId(NonZeroU64);
impl RequestId {
    pub fn new(value: u64) -> Option<Self> {
        NonZeroU64::new(value).map(Self)
    }
    pub fn get(self) -> u64 {
        self.0.get()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Committed,
    NoChange,
    AlreadyCommitted,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommitReceipt {
    pub request_id: RequestId,
    pub revision: u64,
    pub disposition: Disposition,
    pub intent: Option<Intent>,
}
#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Sql(rusqlite::Error),
    UnsafeStore,
    UnsupportedSchema,
    MigrationRequired,
    CorruptState,
    Bound,
    Core(CoreError),
    RequestConflict,
    Unavailable,
    OutcomeUnknown,
    QueueFull,
    Unauthorized,
    RevisionConflict,
    WorkspaceNotFound,
    WorkspaceExists,
    CapabilitiesDisabled,
    InvalidInput,
}
impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Io(_) => "private journal filesystem unavailable",
            Self::Sql(_) => "private journal transaction unavailable",
            Self::UnsafeStore => "unsafe private journal path",
            Self::UnsupportedSchema => "unsupported private journal schema",
            Self::MigrationRequired => "prior journal exists; explicit verified migration required",
            Self::CorruptState => "private journal integrity failure",
            Self::Bound => "private journal bound reached",
            Self::Core(_) => "workspace transition refused",
            Self::RequestConflict => "request identity conflict",
            Self::Unavailable => "private journal unavailable; reopen required",
            Self::OutcomeUnknown => "journal acknowledgement unavailable; reconcile",
            Self::QueueFull => "journal mailbox full; not admitted",
            Self::Unauthorized => "unauthorized host request",
            Self::RevisionConflict => "stale host revision",
            Self::WorkspaceNotFound => "workspace not found",
            Self::WorkspaceExists => "workspace exists",
            Self::CapabilitiesDisabled => "requested capability disabled",
            Self::InvalidInput => "invalid host request",
        })
    }
}
impl std::error::Error for StoreError {}
impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e)
    }
}
impl From<CoreError> for StoreError {
    fn from(e: CoreError) -> Self {
        Self::Core(e)
    }
}
// HostProfile ownership is transferred to this one catalog writer, not cloned.
fn reject_legacy(root: &Path) -> Result<(), StoreError> {
    for name in [
        "journal-v1.log",
        "journal-v1.log.next",
        "workspace-v1.sqlite3",
        "workspace-v1.sqlite3-journal",
        "workspace-v1.sqlite3-wal",
        "workspace-v1.sqlite3-shm",
    ] {
        match fs::symlink_metadata(root.join(name)) {
            Ok(_) => return Err(StoreError::MigrationRequired), // do not open/read/delete
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
fn positive(text: &str) -> Result<u64, StoreError> {
    let n = text.parse::<u64>().map_err(|_| StoreError::CorruptState)?;
    if n == 0 || n.to_string() != text {
        return Err(StoreError::CorruptState);
    }
    Ok(n)
}
fn unsigned(n: i64) -> Result<u64, StoreError> {
    u64::try_from(n).map_err(|_| StoreError::CorruptState)
}
fn sql_int(n: u64) -> Result<i64, StoreError> {
    i64::try_from(n).map_err(|_| StoreError::Bound)
}
/// Fixed canonical binary encoding for journal v1. No arbitrary JSON,
/// strings, unknown command fields, dynamic SQL or external file references.
fn encode_core(command: Command) -> [u8; CMD_BYTES] {
    let key = command.key();
    let (tag, a, b) = match command {
        Command::Queue(_) => (1, 0, 0),
        Command::ArmDispatch(_) => (2, 0, 0),
        Command::ConfirmStarted { fence, .. } => (3, fence.get(), 0),
        Command::ConfirmNoEffect { fence, .. } => (4, fence.get(), 0),
        Command::RequestCancel(_) => (5, 0, 0),
        Command::ConfirmExit { fence, .. } => (6, fence.get(), 0),
        Command::RecordResult { fence, result, .. } => (7, fence.get(), result.get()),
        Command::ReviewResult {
            result,
            reviewer,
            accept: true,
            ..
        } => (8, result.get(), reviewer.get()),
        Command::ReviewResult {
            result,
            reviewer,
            accept: false,
            ..
        } => (9, result.get(), reviewer.get()),
    };
    let mut out = [0; CMD_BYTES];
    out[0] = tag;
    for (slot, value) in out[1..].chunks_exact_mut(8).zip([
        key.workspace.get(),
        key.epoch.get(),
        key.run.get(),
        a,
        b,
    ]) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    out
}
fn decode_core(data: &[u8], state: &Workspace) -> Result<Command, StoreError> {
    if data.len() != CMD_BYTES {
        return Err(StoreError::CorruptState);
    }
    let mut v = [0u64; 5];
    for (n, slot) in v.iter_mut().zip(data[1..].chunks_exact(8)) {
        *n = u64::from_le_bytes(slot.try_into().map_err(|_| StoreError::CorruptState)?);
    }
    let key = RunKey {
        workspace: WorkspaceId::new(v[0]).ok_or(StoreError::CorruptState)?,
        epoch: WorkspaceEpoch::new(v[1]).ok_or(StoreError::CorruptState)?,
        run: RunId::new(v[2]).ok_or(StoreError::CorruptState)?,
    };
    let fence = || {
        state
            .get(key)
            .ok()
            .and_then(|r| r.fence)
            .filter(|f| f.get() == v[3])
            .ok_or(StoreError::CorruptState)
    };
    let command = match data[0] {
        1 => Command::Queue(key),
        2 => Command::ArmDispatch(key),
        3 => Command::ConfirmStarted {
            key,
            fence: fence()?,
        },
        4 => Command::ConfirmNoEffect {
            key,
            fence: fence()?,
        },
        5 => Command::RequestCancel(key),
        6 => Command::ConfirmExit {
            key,
            fence: fence()?,
        },
        7 => Command::RecordResult {
            key,
            fence: fence()?,
            result: ResultId::new(v[4]).ok_or(StoreError::CorruptState)?,
        },
        8 | 9 => Command::ReviewResult {
            key,
            result: ResultId::new(v[3]).ok_or(StoreError::CorruptState)?,
            reviewer: ReviewId::new(v[4]).ok_or(StoreError::CorruptState)?,
            accept: data[0] == 8,
        },
        _ => return Err(StoreError::CorruptState),
    };
    if encode_core(command).as_slice() != data {
        return Err(StoreError::CorruptState);
    }
    Ok(command)
}

// The caller supplies an already held HostProfile. These checks defend
// against accidental overlap and existing unsafe paths; they do not claim
// a same-user adversarial filesystem sandbox or OS-level owner isolation.
fn check_file(path: &Path, allow_missing: bool) -> Result<bool, StoreError> {
    let st = match fs::symlink_metadata(path) {
        Ok(st) => st,
        Err(e) if allow_missing && e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    if st.file_type().is_symlink() || !st.is_file() || st.len() > MAX_DB_BYTES {
        return Err(StoreError::UnsafeStore);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if st.nlink() != 1 || st.mode() & 0o077 != 0 {
            return Err(StoreError::UnsafeStore);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if st.file_attributes() & 0x400 != 0 {
            return Err(StoreError::UnsafeStore);
        }
    }
    Ok(true)
}
fn check_sidecars(root: &Path) -> Result<(), StoreError> {
    // A hot rollback journal may be needed for actual recovery. Let SQLite
    // recover it rather than deleting or interpreting private pages.
    check_file(&root.join(format!("{DB}-journal")), true)?;
    for suffix in ["-wal", "-shm"] {
        if check_file(&root.join(format!("{DB}{suffix}")), true)? {
            return Err(StoreError::UnsafeStore);
        }
    }
    Ok(())
}
fn ensure_db(root: &Path) -> Result<(), StoreError> {
    reject_legacy(root)?;
    check_sidecars(root)?;
    let path = root.join(DB);
    if !check_file(&path, true)? {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(&path)?;
        file.sync_all()?;
        // Parent directory durability for the exclusively created name on
        // Unix. SQLite EXTRA below controls its own transaction/journal sync.
        #[cfg(unix)]
        std::fs::File::open(root)?.sync_all()?;
    }
    check_file(&path, false)?;
    Ok(())
}
fn schema_objects(conn: &Connection) -> Result<Vec<(String, String, String)>, StoreError> {
    let mut st = conn.prepare(
        "SELECT type,name,sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*' ORDER BY name",
    )?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}
fn verify_schema(conn: &Connection, version: i64) -> Result<(), StoreError> {
    let actual = schema_objects(conn)?;
    let mut expected = vec![
        (
            "table".to_owned(),
            "catalog_meta".to_owned(),
            META.to_owned(),
        ),
        (
            "table".to_owned(),
            "request_journal".to_owned(),
            JOURNAL.to_owned(),
        ),
    ];
    match version {
        VERSION => {}
        body if has_body_schema(body) => expected.push((
            "table".to_owned(),
            "transcript_body".to_owned(),
            BODY_TABLE.to_owned(),
        )),
        _ => return Err(StoreError::UnsupportedSchema),
    }
    if actual != expected {
        return Err(StoreError::UnsupportedSchema);
    }
    Ok(())
}

fn schema_version(conn: &Connection) -> Result<i64, StoreError> {
    let version = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !known_schema(version) {
        return Err(StoreError::UnsupportedSchema);
    }
    Ok(version)
}

fn check_health(conn: &Connection) -> Result<(), StoreError> {
    let health: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if health != "ok" {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}

/// Explicit opt-in only; retain the original catalog and all inline bytes.
/// Caller owns the sole profile and immediate transaction. No old rows,
/// old database names, or recovery files are removed or rewritten.
fn stage_body_migration(tx: &Transaction<'_>) -> Result<(), StoreError> {
    if schema_version(tx)? != VERSION {
        return Err(StoreError::UnsupportedSchema);
    }
    verify_schema(tx, VERSION)?;
    check_health(tx)?;
    let (_, original_head) = reconstruct(tx)?;
    tx.execute(BODY_TABLE, [])?;
    tx.pragma_update(None, "user_version", BODY_VERSION)?;
    verify_schema(tx, BODY_VERSION)?;
    if metadata(tx)? != original_head
        || tx.query_row("SELECT count(*) FROM transcript_body", [], |r| {
            r.get::<_, i64>(0)
        })? != 0
    {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}

/// Explicit v3 -> v4 admission only. The SQL tables and all journal/body
/// records are unchanged; only the admitted record-codec version advances.
fn stage_team_migration(tx: &Transaction<'_>) -> Result<(), StoreError> {
    if schema_version(tx)? != BODY_VERSION {
        return Err(StoreError::MigrationRequired);
    }
    verify_schema(tx, BODY_VERSION)?;
    check_health(tx)?;
    let (before, head) = reconstruct(tx)?;
    tx.pragma_update(None, "user_version", TEAM_VERSION)?;
    verify_schema(tx, TEAM_VERSION)?;
    let (after, after_head) = reconstruct(tx)?;
    if before != after || head != after_head {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}
#[cfg(any(test, feature = "team-execution-rehearsal"))]
fn stage_team_queue_migration(tx: &Transaction<'_>) -> Result<(), StoreError> {
    if schema_version(tx)? != TEAM_VERSION {
        return Err(StoreError::MigrationRequired);
    }
    verify_schema(tx, TEAM_VERSION)?;
    check_health(tx)?;
    let (before, head) = reconstruct(tx)?;
    tx.pragma_update(None, "user_version", TEAM_QUEUE_VERSION)?;
    verify_schema(tx, TEAM_QUEUE_VERSION)?;
    let (after, after_head) = reconstruct(tx)?;
    if before != after || head != after_head {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}
#[cfg(feature = "tool-execution-rehearsal")]
fn stage_tool_fixture_migration(tx: &Transaction<'_>) -> Result<(), StoreError> {
    let version = schema_version(tx)?;
    if !matches!(version, TEAM_VERSION | TEAM_QUEUE_VERSION) {
        return Err(StoreError::MigrationRequired);
    }
    verify_schema(tx, version)?;
    check_health(tx)?;
    let (before, head) = reconstruct(tx)?;
    tx.pragma_update(None, "user_version", TOOL_FIXTURE_VERSION)?;
    verify_schema(tx, TOOL_FIXTURE_VERSION)?;
    let (after, after_head) = reconstruct(tx)?;
    if before != after || head != after_head {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}
#[cfg(any(
    all(test, feature = "project-tool-product"),
    all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
    all(target_os = "linux", feature = "project-storage-migration")
))]
fn stage_project_tool_product_migration(tx: &Transaction<'_>) -> Result<(), StoreError> {
    if schema_version(tx)? != TEAM_QUEUE_VERSION {
        return Err(StoreError::MigrationRequired);
    }
    verify_schema(tx, TEAM_QUEUE_VERSION)?;
    check_health(tx)?;
    let (before, head) = reconstruct(tx)?;
    tx.pragma_update(None, "user_version", PRODUCT_TOOL_VERSION)?;
    verify_schema(tx, PRODUCT_TOOL_VERSION)?;
    let (after, after_head) = reconstruct(tx)?;
    if before != after || head != after_head {
        return Err(StoreError::CorruptState);
    }
    Ok(())
}
fn setup(conn: &mut Connection, mode: OpenMode) -> Result<(), StoreError> {
    #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
    if mode == OpenMode::ProjectStorageReadonly {
        return Err(StoreError::InvalidInput);
    }
    #[cfg(any(
        all(test, feature = "project-tool-product"),
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
        all(target_os = "linux", feature = "project-storage-migration")
    ))]
    if mode == OpenMode::ProjectToolProduct {
        return Err(StoreError::InvalidInput);
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    if mode == OpenMode::ToolFixture {
        return Err(StoreError::InvalidInput);
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    if mode == OpenMode::TeamQueue {
        return Err(StoreError::InvalidInput);
    }
    let app: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    // The v7 codec can compile, but no normal application lease may open it
    // until the dedicated live authority/settlement path has been reviewed.
    #[cfg(all(not(test), feature = "project-tool-product"))]
    if version == PRODUCT_TOOL_VERSION {
        return Err(StoreError::UnsupportedSchema);
    }
    #[cfg(feature = "provider-protocol-journal")]
    if (version == PROTOCOL_MODEL_VERSION) != (mode == OpenMode::ProtocolModel) {
        return Err(StoreError::UnsupportedSchema);
    }
    let initialize = app == 0 && version == 0 && schema_objects(conn)?.is_empty();
    if !initialize {
        if app != APP_ID || !known_schema(version) {
            return Err(StoreError::UnsupportedSchema);
        }
        verify_schema(conn, version)?;
        // Do not compose an implicit v2 -> body -> team migration.
        if mode == OpenMode::Team && version == VERSION {
            return Err(StoreError::MigrationRequired);
        }
    }
    let journal_mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    if !journal_mode.eq_ignore_ascii_case("delete") {
        return Err(StoreError::UnsupportedSchema);
    }
    conn.pragma_update(None, "trusted_schema", "OFF")?;
    conn.pragma_update(None, "synchronous", "EXTRA")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let sync: i64 = conn.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
    let fk: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
    if sync != 3 || fk != 1 {
        return Err(StoreError::UnsupportedSchema);
    }
    let page = unsigned(conn.query_row("PRAGMA page_size", [], |r| r.get(0))?)?;
    let pages = unsigned(conn.query_row("PRAGMA page_count", [], |r| r.get(0))?)?;
    if !(512..=65536).contains(&page) || !page.is_power_of_two() || pages > MAX_DB_BYTES / page {
        return Err(StoreError::Bound);
    }
    let max = MAX_DB_BYTES / page;
    let actual =
        unsigned(conn.query_row(&format!("PRAGMA max_page_count={max}"), [], |r| r.get(0))?)?;
    if actual != max {
        return Err(StoreError::Bound);
    }
    if initialize {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(META, [])?;
        tx.execute(JOURNAL, [])?;
        tx.execute(
            "INSERT INTO catalog_meta VALUES(1,0,0,?1)",
            [&[0u8; 32][..]],
        )?;
        tx.pragma_update(None, "application_id", APP_ID)?;
        if mode != OpenMode::Ordinary {
            tx.execute(BODY_TABLE, [])?;
        }
        tx.pragma_update(
            None,
            "user_version",
            match mode {
                OpenMode::Ordinary => VERSION,
                #[cfg(feature = "provider-protocol-journal")]
                OpenMode::ProtocolModel => return Err(StoreError::InvalidInput),
                OpenMode::Body => BODY_VERSION,
                OpenMode::Team => TEAM_VERSION,
                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                OpenMode::TeamQueue => return Err(StoreError::InvalidInput),
                #[cfg(feature = "tool-execution-rehearsal")]
                OpenMode::ToolFixture => return Err(StoreError::InvalidInput),
                #[cfg(any(
                    all(test, feature = "project-tool-product"),
                    all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
                    all(target_os = "linux", feature = "project-storage-migration")
                ))]
                OpenMode::ProjectToolProduct => return Err(StoreError::InvalidInput),
                #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
                OpenMode::ProjectStorageReadonly => return Err(StoreError::InvalidInput),
            },
        )?;
        tx.commit()?;
    } else if version == VERSION && mode == OpenMode::Body {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match stage_body_migration(&tx) {
            Ok(()) => tx.commit()?,
            Err(error) => {
                tx.rollback()?;
                return Err(error);
            }
        }
    } else if version == BODY_VERSION && mode == OpenMode::Team {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match stage_team_migration(&tx) {
            Ok(()) => tx.commit()?,
            Err(error) => {
                tx.rollback()?;
                return Err(error);
            }
        }
    }
    verify_schema(conn, schema_version(conn)?)?;
    check_health(conn)?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Desk {
    title: String,
    workspace: Workspace,
    transcript: transcript::Transcript,
    models: BTreeMap<RunId, ModelBinding>,
    model_ends: BTreeMap<RunId, ModelEndReason>,
    #[cfg(feature = "provider-protocol-journal")]
    protocol_models: BTreeMap<RunId, protocol_model::Binding>,
    team: pixh_team::TeamCatalog,
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    team_runs: team_dispatch::TeamRunBindings,
    #[cfg(feature = "team-execution-product")]
    member_profiles: BTreeMap<pixh_team::MemberId, team_member_profile::TeamMemberProfileBinding>,
    #[cfg(feature = "tool-execution-rehearsal")]
    tool_fixtures: BTreeMap<RunId, tool_fixture::Binding>,
    #[cfg(feature = "project-tool-product")]
    project_runs: BTreeMap<RunId, project_queue::ProjectState>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Catalog {
    revision: u64,
    desks: BTreeMap<WorkspaceId, Desk>,
    selected: Option<WorkspaceId>,
}
// The only extra storage admission while an actual Team set is claimed.
// This is private to the store actor. No generic renderer command or
// externally supplied boolean can instantiate this typed journal path.
#[derive(Clone, Copy)]
enum CatalogExecutionAuthority {
    Ordinary,
    #[cfg(feature = "team-profile-set-mixed-wave")]
    VerifiedTeamSet,
}
#[cfg(feature = "team-profile-set-mixed-wave")]
enum TeamSetJournalRecord {
    Queue(team_dispatch::QueueRecord),
    Arm(TeamArmRecord),
    Settlement(TeamSettlement),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Record {
    Create {
        workspace: WorkspaceId,
        epoch: WorkspaceEpoch,
        capacity: usize,
        title: String,
    },
    Select(Option<WorkspaceId>),
    Core {
        workspace_revision: u64,
        command: Command,
    },
    Transcript(transcript::TranscriptWrite),
    ModelAdmit(model::Admission),
    ModelComplete(model::Completion),
    ModelEnd(model::End),
    #[cfg(feature = "provider-protocol-journal")]
    ProtocolModel(protocol_model::Write),
    Team(team::TeamWrite),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamQueue(team_dispatch::QueueRecord),
    #[cfg(feature = "project-tool-product")]
    ProjectTeamQueue(project_queue::QueueRecord),
    #[cfg(feature = "project-tool-product")]
    ProjectStep(project_steps::Write),
    #[cfg(feature = "project-tool-product")]
    ProjectPrior(project_prior::Write),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamArm(team_dispatch::ArmRecord),
    #[cfg(feature = "team-execution-product")]
    TeamMemberProfile(team_member_profile::Write),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamSettlement(team_dispatch::Settlement),
    #[cfg(feature = "tool-execution-rehearsal")]
    ToolFixture(tool_fixture::Write),
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    TeamQueueCancel {
        workspace_revision: u64,
        key: RunKey,
    },
}
impl Record {
    fn body_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Transcript(write) => write.body_bytes(),
            Self::ModelComplete(done) => done.write.body_bytes(),
            #[cfg(feature = "provider-protocol-journal")]
            Self::ProtocolModel(write) => write.body_bytes(),
            #[cfg(any(test, feature = "team-execution-rehearsal"))]
            Self::TeamSettlement(done) => done.body_bytes(),
            #[cfg(feature = "tool-execution-rehearsal")]
            Self::ToolFixture(done) => done.body_bytes(),
            #[cfg(feature = "project-tool-product")]
            Self::ProjectStep(write) => write.body_bytes(),
            _ => None,
        }
    }
    fn requires_body_schema(&self) -> bool {
        #[cfg(feature = "provider-protocol-journal")]
        if matches!(self, Self::ProtocolModel(_)) {
            return true;
        }
        self.body_bytes().is_some()
            || matches!(
                self,
                Self::ModelAdmit(_) | Self::ModelComplete(_) | Self::ModelEnd(_)
            )
    }
}
fn title_input(value: &str) -> Result<String, StoreError> {
    let trimmed = value.trim();
    // Match renderer JS string length, not Unicode scalar count.
    if trimmed.is_empty() || trimmed.encode_utf16().count() > 256 {
        return Err(StoreError::InvalidInput);
    }
    Ok(trimmed.to_owned())
}
fn u64_at(bytes: &[u8], offset: usize) -> Result<u64, StoreError> {
    Ok(u64::from_le_bytes(
        bytes
            .get(offset..offset + 8)
            .ok_or(StoreError::CorruptState)?
            .try_into()
            .map_err(|_| StoreError::CorruptState)?,
    ))
}
fn encode_record(record: &Record) -> Vec<u8> {
    let mut out = Vec::new();
    match record {
        Record::Create {
            workspace,
            epoch,
            capacity,
            title,
        } => {
            out.push(1);
            for n in [workspace.get(), epoch.get(), *capacity as u64] {
                out.extend_from_slice(&n.to_le_bytes());
            }
            out.extend_from_slice(title.as_bytes());
        }
        Record::Select(id) => {
            out.push(2);
            out.extend_from_slice(&id.map_or(0, WorkspaceId::get).to_le_bytes());
        }
        Record::Core {
            workspace_revision,
            command,
        } => {
            out.push(3);
            out.extend_from_slice(&workspace_revision.to_le_bytes());
            out.extend_from_slice(&encode_core(*command));
        }
        Record::Transcript(write) => write.encode(&mut out),
        Record::ModelAdmit(admission) => admission.encode(&mut out),
        Record::ModelComplete(completion) => completion.encode(&mut out),
        Record::ModelEnd(end) => end.encode(&mut out),
        #[cfg(feature = "provider-protocol-journal")]
        Record::ProtocolModel(write) => write.encode(&mut out),
        Record::Team(write) => write.encode(&mut out),
        #[cfg(any(test, feature = "team-execution-rehearsal"))]
        Record::TeamQueue(write) => write.encode(&mut out),
        #[cfg(feature = "project-tool-product")]
        Record::ProjectTeamQueue(write) => write.encode(&mut out),
        #[cfg(feature = "project-tool-product")]
        Record::ProjectStep(write) => write.encode(&mut out),
        #[cfg(feature = "project-tool-product")]
        Record::ProjectPrior(write) => write.encode(&mut out),
        #[cfg(any(test, feature = "team-execution-rehearsal"))]
        Record::TeamArm(write) => write.encode(&mut out),
        #[cfg(feature = "team-execution-product")]
        Record::TeamMemberProfile(write) => write.encode(&mut out),
        #[cfg(any(test, feature = "team-execution-rehearsal"))]
        Record::TeamSettlement(write) => write.encode(&mut out),
        #[cfg(feature = "tool-execution-rehearsal")]
        Record::ToolFixture(write) => write.encode(&mut out),
        #[cfg(any(test, feature = "team-execution-rehearsal"))]
        Record::TeamQueueCancel {
            workspace_revision,
            key,
        } => {
            out.push(11);
            for n in [
                *workspace_revision,
                key.workspace.get(),
                key.epoch.get(),
                key.run.get(),
            ] {
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
    }
    out
}
fn decode_record(
    raw: &[u8],
    catalog: &Catalog,
    conn: &Connection,
    request: RequestId,
    version: i64,
) -> Result<Record, StoreError> {
    if raw.is_empty() || raw.len() > MAX_RECORD {
        return Err(StoreError::CorruptState);
    }
    let record = match raw[0] {
        1 => {
            if raw.len() < 26 {
                return Err(StoreError::CorruptState);
            }
            let title = std::str::from_utf8(&raw[25..]).map_err(|_| StoreError::CorruptState)?;
            Record::Create {
                workspace: WorkspaceId::new(u64_at(raw, 1)?).ok_or(StoreError::CorruptState)?,
                epoch: WorkspaceEpoch::new(u64_at(raw, 9)?).ok_or(StoreError::CorruptState)?,
                capacity: usize::try_from(u64_at(raw, 17)?)
                    .map_err(|_| StoreError::CorruptState)?,
                title: title_input(title).map_err(|_| StoreError::CorruptState)?,
            }
        }
        2 if raw.len() == 9 => Record::Select(WorkspaceId::new(u64_at(raw, 1)?)),
        3 if raw.len() == 9 + CMD_BYTES => {
            let payload = &raw[9..];
            let id = WorkspaceId::new(u64_at(payload, 1)?).ok_or(StoreError::CorruptState)?;
            let desk = catalog.desks.get(&id).ok_or(StoreError::CorruptState)?;
            Record::Core {
                workspace_revision: u64_at(raw, 1)?,
                command: decode_core(payload, &desk.workspace)?,
            }
        }
        4 => Record::Transcript(transcript::TranscriptWrite::decode(raw)?),
        5 if has_body_schema(version) => Record::Transcript(
            transcript::TranscriptWrite::decode_body(raw, conn, request)?,
        ),
        6 if has_body_schema(version) => Record::ModelAdmit(model::Admission::decode(raw)?),
        7 if has_body_schema(version) => {
            Record::ModelComplete(model::Completion::decode(raw, conn, request)?)
        }
        8 if has_body_schema(version) => Record::ModelEnd(model::End::decode(raw)?),
        #[cfg(feature = "provider-protocol-journal")]
        37..=40 if version == PROTOCOL_MODEL_VERSION => {
            Record::ProtocolModel(protocol_model::Write::decode(raw, conn, request)?)
        }
        9 if has_team_schema(version) => Record::Team(team::TeamWrite::decode(raw)?),
        #[cfg(feature = "team-execution-product")]
        17 if has_team_queue_schema(version) => {
            Record::TeamMemberProfile(team_member_profile::Write::decode(raw)?)
        }
        #[cfg(any(test, feature = "team-execution-rehearsal"))]
        10 if has_team_queue_schema(version) => {
            Record::TeamQueue(team_dispatch::QueueRecord::decode(raw)?)
        }
        #[cfg(any(test, feature = "team-execution-rehearsal"))]
        13..=16 if has_team_queue_schema(version) => {
            Record::TeamSettlement(team_dispatch::Settlement::decode(raw, conn, request)?)
        }
        #[cfg(any(test, feature = "team-execution-rehearsal"))]
        12 if has_team_queue_schema(version) => {
            Record::TeamArm(team_dispatch::ArmRecord::decode(raw)?)
        }
        #[cfg(any(test, feature = "team-execution-rehearsal"))]
        11 if has_team_queue_schema(version) && raw.len() == 33 => Record::TeamQueueCancel {
            workspace_revision: u64_at(raw, 1)?,
            key: RunKey {
                workspace: WorkspaceId::new(u64_at(raw, 9)?).ok_or(StoreError::CorruptState)?,
                epoch: WorkspaceEpoch::new(u64_at(raw, 17)?).ok_or(StoreError::CorruptState)?,
                run: RunId::new(u64_at(raw, 25)?).ok_or(StoreError::CorruptState)?,
            },
        },
        #[cfg(feature = "tool-execution-rehearsal")]
        18..=22 if version == TOOL_FIXTURE_VERSION => {
            Record::ToolFixture(tool_fixture::Write::decode(raw, conn, request)?)
        }
        #[cfg(feature = "project-tool-product")]
        23 if version == PRODUCT_TOOL_VERSION => {
            Record::ProjectTeamQueue(project_queue::QueueRecord::decode(raw)?)
        }
        #[cfg(feature = "project-tool-product")]
        24..=29 | 31 | 32 if version == PRODUCT_TOOL_VERSION => {
            Record::ProjectStep(project_steps::Write::decode(raw, conn, request)?)
        }
        #[cfg(feature = "project-tool-product")]
        30 | 33..=36 if version == PRODUCT_TOOL_VERSION => {
            Record::ProjectPrior(project_prior::Write::decode(raw)?)
        }
        _ => return Err(StoreError::CorruptState),
    };
    if encode_record(&record) != raw {
        return Err(StoreError::CorruptState);
    }
    Ok(record)
}
struct Proposal {
    next: Catalog,
    changed: bool,
    intent: Option<Intent>,
}
impl Catalog {
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    fn project_initial_setup_idle(&self) -> bool {
        self.desks.values().all(|desk| {
            desk.project_runs.is_empty()
                && desk
                    .workspace
                    .list()
                    .all(|run| run.phase == RunPhase::Closed)
        })
    }
    /// No live/uncertain project or ordinary run. Historical project
    /// records are eligible only when replay already proves their exact
    /// fenced terminal core state. Nothing here recovers a live permit.
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    fn project_initial_run_idle(&self) -> bool {
        self.desks.values().all(|desk| {
            desk.workspace
                .list()
                .all(|run| run.phase == RunPhase::Closed)
                && desk
                    .project_runs
                    .iter()
                    .all(|(id, retained)| Self::project_initial_closed_run(desk, *id, retained))
        })
    }

    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    fn project_initial_closed_run(
        desk: &Desk,
        id: RunId,
        retained: &project_queue::ProjectState,
    ) -> bool {
        use pixh_tool_broker::project_protocol::Terminal;
        let key = desk.workspace.key(id);
        let Ok(run) = desk.workspace.get(key) else {
            return false;
        };
        #[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
        if project_recovery::closed_before_dispatch(run, retained) {
            return true;
        }
        let Some(turn) = retained.ledger.turn() else {
            return false;
        };
        if retained.armed_revision.is_none()
            || run.phase != RunPhase::Closed
            || run.closed_by != Some(pixh_core::ClosedBy::ConfirmedExit)
            || run.fence != Some(turn.fence)
            || turn.key != key
        {
            return false;
        }
        match retained.ledger.terminal() {
            Some(Terminal::Completed(_)) => {
                run.result_id.is_some()
                    && !run.cancel_requested
                    && retained.local_result_request.is_some()
                    && retained.ledger.output().is_some()
                    && retained.ledger.disclosure().is_some()
            }
            Some(Terminal::Closed(_)) => run.result_id.is_none(),
            None => false,
        }
    }

    /// A closed-history member may only refresh the exact same existing
    /// profile/model binding to a newer positively activated generation.
    /// No new member binding, route/model replacement, or stale CAS.
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    fn project_same_profile_rebind(&self, write: &team_member_profile::Write) -> bool {
        if !self.project_initial_run_idle() {
            return false;
        }
        let next = &write.binding;
        self.selected == Some(next.scope.workspace)
            && self
                .desks
                .get(&next.scope.workspace)
                .and_then(|desk| desk.member_profiles.get(&next.member))
                .is_some_and(|prior| {
                    prior.scope == next.scope
                        && prior.member == next.member
                        && prior.member_revision == next.member_revision
                        && prior.profile.id == next.profile.id
                        && prior.model == next.model
                        && write.expected_binding_revision == Some(prior.binding_revision)
                        && next.profile.revision > prior.profile.revision
                        && next.provider_catalog_revision > prior.provider_catalog_revision
                })
    }

    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn apply_team_queue(&mut self, write: &team_dispatch::QueueRecord) -> Result<(), StoreError> {
        let key = write.binding.key;
        if self.selected != Some(key.workspace)
            || write.binding.authorized_revision != self.revision
        {
            return Err(StoreError::RevisionConflict);
        }
        // Reuse the sole global allocator, and ensure a replay cannot
        // insert an arbitrary/future/colliding run ID.
        let expected = self.local_queue(key.workspace, key.epoch)?;
        if expected
            != (Record::Core {
                workspace_revision: write.workspace_revision,
                command: Command::Queue(key),
            })
        {
            return Err(StoreError::InvalidInput);
        }
        if self
            .desks
            .values()
            .map(|d| d.workspace.list().count())
            .sum::<usize>()
            >= MAX_RUNS
        {
            return Err(StoreError::Bound);
        }
        let desk = self
            .desks
            .get_mut(&key.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        let (bindings, workspace) = desk.team_runs.propose_queue(
            &desk.team,
            &desk.workspace,
            self.revision,
            write.binding.authorized_revision,
            write.workspace_revision,
            write.binding.clone(),
        )?;
        desk.team_runs = bindings;
        desk.workspace = workspace;
        Ok(())
    }

    fn propose(&self, request: RequestId, record: &Record) -> Result<Proposal, StoreError> {
        let mut next = self.clone();
        let mut intent = None;
        let mut changed = true;
        match record {
            Record::Create {
                workspace,
                epoch,
                capacity,
                title,
            } => {
                if self.desks.contains_key(workspace) {
                    return Err(StoreError::WorkspaceExists);
                }
                if self.desks.len() >= MAX_WORKSPACES {
                    return Err(StoreError::Bound);
                }
                if title_input(title)? != *title {
                    return Err(StoreError::InvalidInput);
                }
                let ws = Workspace::new(*workspace, *epoch, *capacity)?;
                next.desks.insert(
                    *workspace,
                    Desk {
                        title: title.clone(),
                        workspace: ws,
                        transcript: Vec::new(),
                        models: BTreeMap::new(),
                        #[cfg(feature = "provider-protocol-journal")]
                        protocol_models: BTreeMap::new(),
                        model_ends: BTreeMap::new(),
                        #[cfg(any(test, feature = "team-execution-rehearsal"))]
                        team_runs: team_dispatch::TeamRunBindings::default(),
                        #[cfg(feature = "team-execution-product")]
                        member_profiles: BTreeMap::new(),
                        #[cfg(feature = "tool-execution-rehearsal")]
                        tool_fixtures: BTreeMap::new(),
                        #[cfg(feature = "project-tool-product")]
                        project_runs: BTreeMap::new(),
                        team: pixh_team::TeamCatalog::new(pixh_team::Scope {
                            workspace: *workspace,
                            epoch: *epoch,
                        }),
                    },
                );
            }
            Record::Select(id) => {
                if id.is_some_and(|id| !self.desks.contains_key(&id)) {
                    return Err(StoreError::WorkspaceNotFound);
                }
                changed = self.selected != *id;
                next.selected = *id;
            }
            Record::Core {
                workspace_revision,
                command,
            } => {
                model::reject_generic_core(&next, *command)?;
                #[cfg(feature = "tool-execution-rehearsal")]
                if matches!(command, Command::Queue(_))
                    && next.desks.values().any(|d| {
                        d.tool_fixtures.values().any(|b| {
                            d.workspace
                                .get(b.identity.key)
                                .is_ok_and(|r| r.phase != RunPhase::Closed)
                        })
                    })
                {
                    return Err(StoreError::Unavailable);
                }
                #[cfg(feature = "tool-execution-rehearsal")]
                if next
                    .desks
                    .get(&command.key().workspace)
                    .is_some_and(|d| d.tool_fixtures.contains_key(&command.key().run))
                {
                    return Err(StoreError::Core(CoreError::InvalidPhase));
                }
                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                if next
                    .desks
                    .get(&command.key().workspace)
                    .is_some_and(|d| d.team_runs.contains_run(command.key()))
                {
                    return Err(StoreError::Core(CoreError::InvalidPhase));
                }
                (changed, intent) = next.apply_core(*workspace_revision, *command)?;
            }
            Record::Transcript(write) => {
                model::reject_generic_reply(&next, write)?;
                transcript::append(&mut next, request, write)?;
            }
            Record::ModelAdmit(admission) => intent = Some(model::admit(&mut next, admission)?),
            Record::ModelComplete(done) => model::complete(&mut next, request, done)?,
            Record::ModelEnd(end) => model::end(&mut next, end)?,
            #[cfg(feature = "provider-protocol-journal")]
            Record::ProtocolModel(write) => {
                intent = protocol_model::apply(&mut next, request, write)?
            }
            #[cfg(feature = "tool-execution-rehearsal")]
            Record::ToolFixture(write) => intent = tool_fixture::apply(&mut next, request, write)?,
            Record::Team(write) => {
                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                team::verify_retained_team_edit(&next, write)?;
                changed = team::apply(&mut next, write)?;
            }
            #[cfg(any(test, feature = "team-execution-rehearsal"))]
            Record::TeamQueue(write) => next.apply_team_queue(write)?,
            #[cfg(feature = "project-tool-product")]
            Record::ProjectTeamQueue(write) => project_queue::apply(&mut next, write)?,
            #[cfg(feature = "project-tool-product")]
            Record::ProjectStep(write) => project_steps::apply(&mut next, request, write)?,
            #[cfg(feature = "project-tool-product")]
            Record::ProjectPrior(write) => project_prior::apply(&mut next, request, write)?,
            #[cfg(feature = "team-execution-product")]
            Record::TeamMemberProfile(write) => team_member_profile::apply(&mut next, write)?,
            #[cfg(any(test, feature = "team-execution-rehearsal"))]
            Record::TeamSettlement(record) => {
                let key = record.target().key;
                if next.selected != Some(key.workspace) {
                    return Err(StoreError::InvalidInput);
                }
                let desk = next
                    .desks
                    .get_mut(&key.workspace)
                    .ok_or(StoreError::WorkspaceNotFound)?;
                #[cfg(feature = "project-tool-product")]
                if desk.project_runs.contains_key(&key.run) {
                    return Err(StoreError::CapabilitiesDisabled);
                }
                desk.team_runs
                    .settle(&mut desk.workspace, request, record)?;
            }
            #[cfg(any(test, feature = "team-execution-rehearsal"))]
            Record::TeamArm(record) => {
                if next.selected != Some(record.key.workspace) {
                    return Err(StoreError::InvalidInput);
                }
                let desk = next
                    .desks
                    .get_mut(&record.key.workspace)
                    .ok_or(StoreError::WorkspaceNotFound)?;
                #[cfg(feature = "project-tool-product")]
                if desk.project_runs.contains_key(&record.key.run) {
                    // Generic text-only arm cannot activate historical project mode.
                    return Err(StoreError::CapabilitiesDisabled);
                }
                let (workspace, launch) = desk.team_runs.propose_arm(
                    &desk.team,
                    &desk.workspace,
                    next.revision,
                    record,
                )?;
                desk.workspace = workspace;
                intent = Some(launch);
            }
            #[cfg(any(test, feature = "team-execution-rehearsal"))]
            Record::TeamQueueCancel {
                workspace_revision,
                key,
            } => {
                if next.selected != Some(key.workspace) {
                    return Err(StoreError::InvalidInput);
                }
                let desk = next
                    .desks
                    .get(&key.workspace)
                    .ok_or(StoreError::WorkspaceNotFound)?;
                if !desk.team_runs.contains_run(*key)
                    || desk.workspace.get(*key)?.phase != RunPhase::Queued
                {
                    return Err(StoreError::Core(CoreError::InvalidPhase));
                }
                (changed, intent) =
                    next.apply_core(*workspace_revision, Command::RequestCancel(*key))?;
                if !changed || intent.is_some() {
                    return Err(StoreError::CorruptState);
                }
            }
        }
        if changed {
            next.revision = self
                .revision
                .checked_add(1)
                .filter(|v| *v <= MAX_REV)
                .ok_or(StoreError::Bound)?;
        }
        Ok(Proposal {
            next,
            changed,
            intent,
        })
    }
    // One shared core transition path, including global run-ID rules.
    fn apply_core(
        &mut self,
        workspace_revision: u64,
        command: Command,
    ) -> Result<(bool, Option<Intent>), StoreError> {
        let key = command.key();
        let current = self
            .desks
            .get(&key.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if current.workspace.epoch() != key.epoch {
            return Err(StoreError::Core(CoreError::ScopeMismatch));
        }
        if matches!(command, Command::Queue(_)) {
            if self
                .desks
                .values()
                .any(|d| d.workspace.list().any(|r| r.key.run == key.run))
            {
                return Err(StoreError::Core(CoreError::RunIdAlreadyUsed));
            }
            if self
                .desks
                .values()
                .map(|d| d.workspace.list().count())
                .sum::<usize>()
                >= MAX_RUNS
            {
                return Err(StoreError::Bound);
            }
        }
        let desk = self
            .desks
            .get_mut(&key.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        let p = desk.workspace.propose(workspace_revision, command)?;
        let changed = p.changed();
        let intent = p.intent();
        desk.workspace = p.into_next();
        Ok((changed, intent))
    }
    fn core_record(&self, command: Command) -> Result<Record, StoreError> {
        let desk = self
            .desks
            .get(&command.key().workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        Ok(Record::Core {
            workspace_revision: desk.workspace.revision(),
            command,
        })
    }
    fn local_queue(
        &self,
        workspace: WorkspaceId,
        epoch: WorkspaceEpoch,
    ) -> Result<Record, StoreError> {
        let desk = self
            .desks
            .get(&workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.workspace.epoch() != epoch {
            return Err(StoreError::Core(CoreError::ScopeMismatch));
        }
        let high = self
            .desks
            .values()
            .flat_map(|d| d.workspace.list())
            .map(|r| r.key.run.get())
            .max()
            .unwrap_or(0);
        let run =
            RunId::new(high.checked_add(1).ok_or(StoreError::Bound)?).ok_or(StoreError::Bound)?;
        self.core_record(Command::Queue(desk.workspace.key(run)))
    }
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    fn team_queue_record(
        &self,
        expected: u64,
        task: team_dispatch::TaskExpectation,
        selection: ModelSelection,
        request_sha256: [u8; 32],
    ) -> Result<Record, StoreError> {
        if self.selected != Some(task.scope.workspace) || self.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        let Record::Core {
            workspace_revision,
            command: Command::Queue(key),
        } = self.local_queue(task.scope.workspace, task.scope.epoch)?
        else {
            return Err(StoreError::CorruptState);
        };
        Ok(Record::TeamQueue(team_dispatch::QueueRecord {
            workspace_revision,
            binding: team_dispatch::Binding {
                task,
                key,
                authorized_revision: expected,
                selection,
                request_sha256,
            },
        }))
    }
    fn local_cancel(&self, key: RunKey) -> Result<Record, StoreError> {
        let desk = self
            .desks
            .get(&key.workspace)
            .ok_or(StoreError::WorkspaceNotFound)?;
        if desk.workspace.get(key)?.phase != RunPhase::Queued {
            return Err(StoreError::Core(CoreError::InvalidPhase));
        }
        self.core_record(Command::RequestCancel(key))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Head {
    revision: u64,
    entries: u64,
    digest: [u8; 32],
}
fn metadata(conn: &Connection) -> Result<Head, StoreError> {
    let (rev, entries, digest): (i64, i64, Vec<u8>) = conn.query_row(
        "SELECT revision,entries,head FROM catalog_meta WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let revision = unsigned(rev)?;
    let entries = unsigned(entries)?;
    if revision > entries || entries > MAX_ENTRIES || revision > MAX_REV {
        return Err(StoreError::CorruptState);
    }
    Ok(Head {
        revision,
        entries,
        digest: digest.try_into().map_err(|_| StoreError::CorruptState)?,
    })
}
// Incremental corruption detection. Not an authenticated log or proof against
// a same-user attacker capable of replacing every row and metadata digest.
fn step_digest(
    previous: [u8; 32],
    seq: u64,
    request: RequestId,
    prior: u64,
    after: u64,
    changed: bool,
    payload: &[u8],
) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"PIXH-catalog-v2\0");
    hash.update(previous);
    for n in [seq, request.get(), prior, after, payload.len() as u64] {
        hash.update(n.to_le_bytes());
    }
    hash.update([u8::from(changed)]);
    hash.update(payload);
    hash.finalize().into()
}
fn reconstruct(conn: &Connection) -> Result<(Catalog, Head), StoreError> {
    let version = schema_version(conn)?;
    let mut referenced_bodies = 0u64;
    let expected = metadata(conn)?;
    let mut state = Catalog::default();
    let mut head = Head {
        revision: 0,
        entries: 0,
        digest: [0; 32],
    };
    let mut st=conn.prepare("SELECT seq,request_id,prior_revision,committed_revision,changed,payload,digest FROM request_journal ORDER BY seq")?;
    let mut rows = st.query([])?;
    while let Some(row) = rows.next()? {
        let seq = unsigned(row.get(0)?)?;
        let request =
            RequestId::new(positive(&row.get::<_, String>(1)?)?).ok_or(StoreError::CorruptState)?;
        let prior = unsigned(row.get(2)?)?;
        let after = unsigned(row.get(3)?)?;
        let changed = match row.get::<_, i64>(4)? {
            0 => false,
            1 => true,
            _ => return Err(StoreError::CorruptState),
        };
        let payload: Vec<u8> = row.get(5)?;
        let recorded: Vec<u8> = row.get(6)?;
        if seq != head.entries + 1
            || seq > MAX_ENTRIES
            || prior != head.revision
            || payload.len() > MAX_RECORD
        {
            return Err(StoreError::CorruptState);
        }
        let digest = step_digest(head.digest, seq, request, prior, after, changed, &payload);
        if recorded.as_slice() != digest.as_slice() {
            return Err(StoreError::CorruptState);
        }
        let record = decode_record(&payload, &state, conn, request, version)?;
        if record.body_bytes().is_some() {
            referenced_bodies += 1;
        }
        let p = state
            .propose(request, &record)
            .map_err(|_| StoreError::CorruptState)?;
        if p.changed != changed || p.next.revision != after {
            return Err(StoreError::CorruptState);
        }
        // Pure state reconstruction; discard historical intent unconditionally.
        state = p.next;
        head = Head {
            revision: after,
            entries: seq,
            digest,
        };
    }
    if head != expected {
        return Err(StoreError::CorruptState);
    }
    if has_body_schema(version) {
        let actual: i64 =
            conn.query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))?;
        if unsigned(actual)? != referenced_bodies {
            return Err(StoreError::CorruptState);
        }
        // Count plus exact per-reference lookup rejects even a body attached
        // to a valid inline/other ledger row, not just missing FK parents.
        let mut foreign = conn.prepare("PRAGMA foreign_key_check(transcript_body)")?;
        if foreign.exists([])? {
            return Err(StoreError::CorruptState);
        }
    }
    Ok((state, head))
}

struct Prepared {
    next: Catalog,
    head: Head,
    receipt: CommitReceipt,
}
enum Plan {
    Duplicate(CommitReceipt),
    New(Prepared),
}
struct Fault {
    error: StoreError,
    poison: bool,
}
impl Fault {
    fn poison(error: impl Into<StoreError>) -> Self {
        Self {
            error: error.into(),
            poison: true,
        }
    }
    fn rolled_back(error: StoreError) -> Self {
        let poison = matches!(
            error,
            StoreError::Sql(_)
                | StoreError::Io(_)
                | StoreError::CorruptState
                | StoreError::UnsafeStore
                | StoreError::UnsupportedSchema
        );
        Self { error, poison }
    }
}
fn next_request(tx: &Transaction<'_>) -> Result<RequestId, StoreError> {
    let old:Option<String>=tx.query_row("SELECT request_id FROM request_journal ORDER BY length(request_id) DESC, request_id COLLATE BINARY DESC LIMIT 1",[],|r|r.get(0)).optional()?;
    let high = old.as_deref().map(positive).transpose()?.unwrap_or(0);
    RequestId::new(high.checked_add(1).ok_or(StoreError::Bound)?).ok_or(StoreError::Bound)
}
#[derive(Clone, Copy)]
enum CatalogWriteMode {
    Ordinary,
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
    CompatibleV7Local,
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-model"))]
    CompatibleV7Model,
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
    CompatibleV7Team,
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    CompatibleV7ProjectInitial,
    #[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
    CompatibleV7ProjectRecovery,
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    InitialFixture,
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    LocalReadFixture,
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    ContinuationFixture,
}
impl CatalogWriteMode {
    #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
    fn local_read_fixture(self) -> bool {
        #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
        if self.continuation_fixture() {
            return true;
        }
        matches!(self, Self::LocalReadFixture)
    }
    #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
    fn continuation_fixture(self) -> bool {
        matches!(self, Self::ContinuationFixture)
    }
    fn initial_fixture(self) -> bool {
        #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
        if self.local_read_fixture() {
            return true;
        }
        #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
        if matches!(self, Self::InitialFixture) {
            return true;
        }
        false
    }
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    fn restrict_fixture(
        self,
        state: &Catalog,
        version: i64,
        requested: Option<RequestId>,
        local_only: bool,
        record: &Record,
    ) -> Result<(), StoreError> {
        if !self.initial_fixture() {
            return Ok(());
        }
        if requested.is_some() || !local_only {
            return Err(StoreError::CapabilitiesDisabled);
        }
        // The owned fixture bootstraps exactly one synthetic workspace and
        // task. Ordinary model/team dispatch, generic core commands, extra
        // transcripts, review, local IO and continuation are not admitted.
        use pixh_provider::registry::project_evidence::owned_loopback_fixture::{
            FIXTURE_MEMBER_ROLE, FIXTURE_MODEL, FIXTURE_TASK_DESCRIPTION, FIXTURE_TASK_TITLE,
        };
        use pixh_team::{Command as T, MemberId, MemberKind, Scope, TaskId, TaskKind};
        let scope = Scope {
            workspace: WorkspaceId::new(1).expect("fixture workspace"),
            epoch: WorkspaceEpoch::new(1).expect("fixture epoch"),
        };
        let member = MemberId::new(3).expect("fixture member");
        let task = TaskId::new(4).expect("fixture task");
        let allowed = match record {
            Record::Create {
                workspace,
                epoch,
                capacity,
                title,
            } => {
                version == VERSION
                    && state.revision == 0
                    && *workspace == scope.workspace
                    && *epoch == scope.epoch
                    && *capacity == 2
                    && title == "Fixture desk"
            }
            Record::Select(Some(workspace)) => {
                version == VERSION && state.revision == 1 && workspace.get() == 1
            }
            Record::Team(write) if version == PRODUCT_TOOL_VERSION => {
                let fixed = match state.revision {
                    2 => T::CreateMember {
                        id: member,
                        kind: MemberKind::AgentSeat,
                        name: "Fixture seat".into(),
                        role_label: FIXTURE_MEMBER_ROLE.into(),
                    },
                    3 => T::CreateTask {
                        id: task,
                        kind: TaskKind::PlannedExecution,
                        title: FIXTURE_TASK_TITLE.into(),
                        description: FIXTURE_TASK_DESCRIPTION.into(),
                        dependencies: vec![],
                    },
                    4 => T::Assign {
                        task,
                        expected_assignment_revision: 4,
                        member: Some(member),
                    },
                    _ => return Err(StoreError::CapabilitiesDisabled),
                };
                *write == team::TeamWrite::new(scope, fixed)?
            }
            Record::TeamMemberProfile(write) => {
                version == PRODUCT_TOOL_VERSION
                    && state.revision == 5
                    && write.expected_binding_revision.is_none()
                    && write.binding
                        == team_member_profile::TeamMemberProfileBinding {
                            scope,
                            member,
                            member_revision: 3,
                            binding_revision: 6,
                            provider_catalog_revision: 3,
                            profile: ProviderVersion { id: 1, revision: 3 },
                            model: FIXTURE_MODEL.into(),
                        }
            }
            Record::ProjectTeamQueue(write) => {
                version == PRODUCT_TOOL_VERSION
                    && state.revision == 6
                    && write.queue.binding.task.scope == scope
                    && write.queue.binding.task.task == task
                    && write.queue.binding.task.member == member
                    && write.mode.member_binding_revision == 6
                    && write.queue.binding.selection.profile_id == 1
                    && write.queue.binding.selection.profile_revision == 3
                    && write.queue.binding.selection.model == FIXTURE_MODEL
            }
            Record::ProjectStep(
                project_steps::Write::Arm(_) | project_steps::Write::Requested(_),
            ) => version == PRODUCT_TOOL_VERSION,
            #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
            Record::ProjectStep(project_steps::Write::Admit(_)) => {
                self.local_read_fixture() && version == PRODUCT_TOOL_VERSION && state.revision == 9
            }
            #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
            Record::ProjectStep(project_steps::Write::LocalResult(_)) => {
                self.local_read_fixture() && version == PRODUCT_TOOL_VERSION && state.revision == 10
            }
            #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
            Record::ProjectStep(project_steps::Write::DisclosureArm(_)) => {
                self.continuation_fixture()
                    && version == PRODUCT_TOOL_VERSION
                    && state.revision == 11
            }
            #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
            Record::ProjectStep(project_steps::Write::Finish(_)) => {
                self.continuation_fixture()
                    && version == PRODUCT_TOOL_VERSION
                    && state.revision == 12
            }
            Record::ProjectStep(project_steps::Write::Close(c)) => {
                #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
                if self.continuation_fixture()
                    && version == PRODUCT_TOOL_VERSION
                    && state.revision == 12
                {
                    use pixh_tool_broker::project_protocol::CloseReason::*;
                    return if matches!(
                        c.reason,
                        ContinuationNotAttempted | ContinuationOutcomeUnknown
                    ) {
                        Ok(())
                    } else {
                        Err(StoreError::CapabilitiesDisabled)
                    };
                }
                #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
                if self.local_read_fixture() && version == PRODUCT_TOOL_VERSION {
                    use pixh_tool_broker::project_protocol::CloseReason::*;
                    return if matches!(
                        (state.revision, c.reason),
                        (9, DeniedBeforeAdmission)
                            | (10, LocalNotAttempted | LocalOutcomeUnknown)
                            | (11, DisclosureDenied)
                    ) {
                        Ok(())
                    } else {
                        Err(StoreError::CapabilitiesDisabled)
                    };
                }
                version == PRODUCT_TOOL_VERSION
                    && c.reason
                        == pixh_tool_broker::project_protocol::CloseReason::DeniedBeforeAdmission
            }
            Record::ProjectPrior(
                project_prior::Write::CancelQueue(_)
                | project_prior::Write::CancelArmed(_)
                | project_prior::Write::ObservedStop(_),
            ) => version == PRODUCT_TOOL_VERSION,
            _ => false,
        };
        if !allowed {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct CatalogWritePolicy {
    mode: CatalogWriteMode,
    local_only: bool,
}

#[cfg(test)]
fn plan_tx(
    tx: &Transaction<'_>,
    state: &Catalog,
    head: Head,
    requested: Option<RequestId>,
    expected: u64,
    build: impl FnOnce(&Catalog) -> Result<Record, StoreError>,
    local_only: bool,
) -> Result<Plan, StoreError> {
    plan_tx_with_policy(
        tx,
        state,
        head,
        requested,
        expected,
        build,
        CatalogWritePolicy {
            mode: CatalogWriteMode::Ordinary,
            local_only,
        },
    )
}

fn plan_tx_with_policy(
    tx: &Transaction<'_>,
    state: &Catalog,
    head: Head,
    requested: Option<RequestId>,
    expected: u64,
    build: impl FnOnce(&Catalog) -> Result<Record, StoreError>,
    policy: CatalogWritePolicy,
) -> Result<Plan, StoreError> {
    if metadata(tx)? != head || state.revision != head.revision {
        return Err(StoreError::CorruptState);
    }
    let (n, last): (i64, i64) = tx.query_row(
        "SELECT count(*),coalesce(max(seq),0) FROM request_journal",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if unsigned(n)? != head.entries || unsigned(last)? != head.entries {
        return Err(StoreError::CorruptState);
    }
    // Explicit native retry carries the original typed Record, not a
    // reconstructed current workspace revision. Local auto-ID requests never
    // retry unknown delivery: stale global revision is refused first.
    if requested.is_none() && expected != head.revision {
        return Err(StoreError::RevisionConflict);
    }
    let record = build(state)?;
    let body = record.body_bytes();
    let version = schema_version(tx)?;
    #[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
    let project_recovery = matches!(policy.mode, CatalogWriteMode::CompatibleV7ProjectRecovery);
    #[cfg(all(
        feature = "project-tool-product",
        not(all(target_os = "linux", feature = "project-storage-project-recovery"))
    ))]
    let project_recovery = false;
    #[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
    if project_recovery
        && (version != PRODUCT_TOOL_VERSION
            || requested.is_some()
            || !policy.local_only
            || !matches!(
                &record,
                Record::ProjectPrior(
                    project_prior::Write::Queue(_) | project_prior::Write::Armed(_)
                )
            ))
    {
        return Err(StoreError::CapabilitiesDisabled);
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    let project_initial_product =
        matches!(policy.mode, CatalogWriteMode::CompatibleV7ProjectInitial);
    #[cfg(all(
        feature = "project-tool-product",
        not(all(target_os = "linux", feature = "project-storage-project-initial"))
    ))]
    let project_initial_product = false;
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    if project_initial_product {
        // Local team task edits may prepare another task after exact
        // terminal history. Provider/member profile changes stay frozen.
        let permitted_setup = (state.project_initial_run_idle()
            && matches!(&record, Record::Team(_)))
            || (state.project_initial_setup_idle()
                && matches!(&record, Record::TeamMemberProfile(_)));
        let permitted_review = state.project_initial_run_idle()
            && matches!(
                &record,
                Record::ProjectStep(project_steps::Write::Review(_))
            );
        let permitted_rebind = matches!(&record, Record::TeamMemberProfile(write)
            if state.project_same_profile_rebind(write));
        let permitted_initial = matches!(
            &record,
            Record::ProjectTeamQueue(_)
                | Record::ProjectStep(
                    project_steps::Write::Arm(_)
                        | project_steps::Write::Requested(_)
                        | project_steps::Write::Admit(_)
                        | project_steps::Write::LocalResult(_)
                        | project_steps::Write::DisclosureArm(_)
                        | project_steps::Write::Finish(_)
                )
                | Record::ProjectStep(project_steps::Write::Close(
                    pixh_tool_broker::project_protocol::Close {
                        reason:
                            pixh_tool_broker::project_protocol::CloseReason::DeniedBeforeAdmission
                                | pixh_tool_broker::project_protocol::CloseReason::DisclosureDenied
                            | pixh_tool_broker::project_protocol::CloseReason::ContinuationOutcomeUnknown
                            | pixh_tool_broker::project_protocol::CloseReason::ContinuationNotAttempted,
                        ..
                    }
                ))
        );
        let permitted =
            permitted_setup || permitted_initial || permitted_review || permitted_rebind;
        if version != PRODUCT_TOOL_VERSION
            || requested.is_some()
            || !policy.local_only
            || !permitted
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
    let ordinary_team = matches!(policy.mode, CatalogWriteMode::CompatibleV7Team);
    #[cfg(not(all(target_os = "linux", feature = "project-storage-ordinary-team")))]
    let ordinary_team = false;
    let _ = ordinary_team;
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-model"))]
    let ordinary_model =
        matches!(policy.mode, CatalogWriteMode::CompatibleV7Model) || ordinary_team;
    #[cfg(all(
        target_os = "linux",
        feature = "project-storage-ordinary-compat",
        not(feature = "project-storage-ordinary-model")
    ))]
    let ordinary_model = false;
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
    if matches!(policy.mode, CatalogWriteMode::CompatibleV7Local) || ordinary_model {
        // Existing local commands only. No raw scheduler/assistant writes,
        // caller-assigned request IDs, project or execution records.
        let permitted = match &record {
            Record::Create { .. } | Record::Select(Some(_)) => true,
            Record::Core {
                command: Command::Queue(_),
                ..
            } => policy.local_only,
            Record::Core {
                command: Command::RequestCancel(key),
                ..
            } => {
                policy.local_only
                    || (ordinary_model
                        && state
                            .desks
                            .get(&key.workspace)
                            .is_some_and(|desk| desk.models.contains_key(&key.run)))
            }
            Record::ModelAdmit(_) => ordinary_model && !policy.local_only,
            Record::ModelComplete(_) | Record::ModelEnd(_) => ordinary_model && policy.local_only,
            Record::Transcript(write) => policy.local_only && write.reply_to.is_none(),
            Record::Team(_) => policy.local_only,
            Record::TeamQueue(_)
            | Record::TeamMemberProfile(_)
            | Record::TeamSettlement(_)
            | Record::TeamQueueCancel { .. } => ordinary_team && policy.local_only,
            Record::TeamArm(_) => ordinary_team && !policy.local_only,
            _ => false,
        };
        if version != PRODUCT_TOOL_VERSION || requested.is_some() || !permitted {
            return Err(StoreError::CapabilitiesDisabled);
        }
    }
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    policy
        .mode
        .restrict_fixture(state, version, requested, policy.local_only, &record)?;
    if (record.requires_body_schema() && !has_body_schema(version))
        || (matches!(record, Record::Team(_)) && !has_team_schema(version))
    {
        return Err(StoreError::MigrationRequired);
    }
    #[cfg(all(test, feature = "project-tool-product"))]
    let project_queue_cancel = version == PRODUCT_TOOL_VERSION
        && matches!(&record, Record::TeamQueueCancel { key, .. }
            if state.desks.get(&key.workspace).is_some_and(|desk| desk.project_runs.contains_key(&key.run)));
    #[cfg(all(
        any(test, feature = "team-execution-rehearsal"),
        not(all(test, feature = "project-tool-product"))
    ))]
    let project_queue_cancel = false;
    #[cfg(feature = "project-tool-product")]
    if matches!(
        record,
        Record::ProjectTeamQueue(_) | Record::ProjectStep(_) | Record::ProjectPrior(_)
    ) && (version != PRODUCT_TOOL_VERSION
        || !(cfg!(test)
            || policy.mode.initial_fixture()
            || project_initial_product
            || project_recovery))
    {
        return Err(StoreError::MigrationRequired);
    }
    #[cfg(any(
        all(test, feature = "project-tool-product"),
        all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
        all(target_os = "linux", feature = "project-storage-ordinary-team")
    ))]
    let ordinary_v7_record = version == PRODUCT_TOOL_VERSION
        && (cfg!(test) || policy.mode.initial_fixture() || ordinary_team)
        && match &record {
            Record::TeamQueue(_) | Record::TeamMemberProfile(_) => true,
            Record::TeamQueueCancel { key, .. } => !state
                .desks
                .get(&key.workspace)
                .is_some_and(|desk| desk.project_runs.contains_key(&key.run)),
            Record::TeamArm(arm) => !state
                .desks
                .get(&arm.key.workspace)
                .is_some_and(|desk| desk.project_runs.contains_key(&arm.key.run)),
            Record::TeamSettlement(settlement) => {
                let key = settlement.target().key;
                !state
                    .desks
                    .get(&key.workspace)
                    .is_some_and(|desk| desk.project_runs.contains_key(&key.run))
            }
            _ => false,
        };
    #[cfg(all(
        any(test, feature = "team-execution-rehearsal"),
        not(any(
            all(test, feature = "project-tool-product"),
            all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
            all(target_os = "linux", feature = "project-storage-ordinary-team")
        ))
    ))]
    let ordinary_v7_record = false;
    #[cfg(any(test, feature = "team-execution-rehearsal"))]
    if matches!(
        record,
        Record::TeamQueue(_)
            | Record::TeamQueueCancel { .. }
            | Record::TeamArm(_)
            | Record::TeamSettlement(_)
    ) && version != TEAM_QUEUE_VERSION
        && !project_queue_cancel
        && !ordinary_v7_record
    {
        return Err(StoreError::MigrationRequired);
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    let project_initial_member_profile = project_initial_product && version == PRODUCT_TOOL_VERSION;
    #[cfg(all(
        feature = "team-execution-product",
        not(all(target_os = "linux", feature = "project-storage-project-initial"))
    ))]
    let project_initial_member_profile = false;
    #[cfg(feature = "team-execution-product")]
    if matches!(record, Record::TeamMemberProfile(_))
        && version != TEAM_QUEUE_VERSION
        && !ordinary_v7_record
        && !project_initial_member_profile
    {
        return Err(StoreError::MigrationRequired);
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    if matches!(record, Record::ToolFixture(_)) && version != TOOL_FIXTURE_VERSION {
        return Err(StoreError::MigrationRequired);
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    if version == TOOL_FIXTURE_VERSION
        && matches!(
            record,
            Record::ModelAdmit(_) | Record::ModelComplete(_) | Record::ModelEnd(_)
        )
    {
        return Err(StoreError::CapabilitiesDisabled);
    }
    #[cfg(feature = "provider-protocol-journal")]
    if version == PROTOCOL_MODEL_VERSION && matches!(record, Record::ModelAdmit(_)) {
        // Existing v3 tag6 records are replayable; no new legacy admission
        // in the isolated v8 rehearsal session.
        return Err(StoreError::CapabilitiesDisabled);
    }
    #[cfg(feature = "provider-protocol-journal")]
    if let Record::ProtocolModel(write) = &record
        && (version != PROTOCOL_MODEL_VERSION
            || requested.is_some()
            || !matches!(policy.mode, CatalogWriteMode::Ordinary)
            || write.is_admit() == policy.local_only)
    {
        return Err(StoreError::CapabilitiesDisabled);
    }
    let payload = encode_record(&record);
    if payload.len() > MAX_RECORD {
        return Err(StoreError::Bound);
    }
    let id = match requested {
        Some(id) => id,
        None => next_request(tx)?,
    };
    let text = id.get().to_string();
    let old:Option<(i64,i64,i64,Vec<u8>)>=tx.query_row(
      "SELECT prior_revision,committed_revision,changed,payload FROM request_journal WHERE request_id=?1",[&text],
      |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    if let Some((prior, after, changed, stored)) = old {
        if unsigned(prior)? != expected || stored != payload {
            return Err(StoreError::RequestConflict);
        }
        let revision = unsigned(after)?;
        if ![0, 1].contains(&changed)
            || revision.checked_sub(expected) != Some(changed as u64)
            || revision > head.revision
        {
            return Err(StoreError::CorruptState);
        }
        if let Some(bytes) = body {
            transcript::verify_body(tx, id, bytes)?;
        }
        return Ok(Plan::Duplicate(CommitReceipt {
            request_id: id,
            revision,
            disposition: Disposition::AlreadyCommitted,
            intent: None,
        }));
    }
    if expected != head.revision {
        return Err(StoreError::RevisionConflict);
    }
    if head.entries >= MAX_ENTRIES {
        return Err(StoreError::Bound);
    }
    let p = state.propose(id, &record)?;
    if (policy.local_only || policy.mode.initial_fixture())
        && (p.intent.is_some() || (!p.changed && !matches!(record, Record::Team(_))))
    {
        return Err(StoreError::CorruptState);
    }
    let revision = p.next.revision;
    let seq = head.entries + 1;
    let digest = step_digest(
        head.digest,
        seq,
        id,
        expected,
        revision,
        p.changed,
        &payload,
    );
    tx.execute(
        "INSERT INTO request_journal VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            sql_int(seq)?,
            text,
            sql_int(expected)?,
            sql_int(revision)?,
            if p.changed { 1 } else { 0 },
            payload,
            &digest[..]
        ],
    )?;
    if let Some(bytes) = body {
        transcript::insert_body(tx, id, bytes)?;
    }
    let changed=tx.execute("UPDATE catalog_meta SET revision=?1,entries=?2,head=?3 WHERE singleton=1 AND revision=?4 AND entries=?5 AND head=?6",
      params![sql_int(revision)?,sql_int(seq)?,&digest[..],sql_int(head.revision)?,sql_int(head.entries)?,&head.digest[..]])?;
    if changed != 1 {
        return Err(StoreError::CorruptState);
    }
    Ok(Plan::New(Prepared {
        next: p.next,
        head: Head {
            revision,
            entries: seq,
            digest,
        },
        receipt: CommitReceipt {
            request_id: id,
            revision,
            disposition: if p.changed {
                Disposition::Committed
            } else {
                Disposition::NoChange
            },
            intent: p.intent,
        },
    }))
}
fn transact(
    conn: &mut Connection,
    state: &Catalog,
    head: Head,
    requested: Option<RequestId>,
    expected: u64,
    build: impl FnOnce(&Catalog) -> Result<Record, StoreError>,
    policy: CatalogWritePolicy,
) -> Result<Plan, Fault> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Fault::poison)?;
    match plan_tx_with_policy(&tx, state, head, requested, expected, build, policy) {
        Ok(Plan::Duplicate(r)) => {
            tx.rollback().map_err(Fault::poison)?;
            Ok(Plan::Duplicate(r))
        }
        Ok(Plan::New(p)) => {
            tx.commit().map_err(Fault::poison)?;
            Ok(Plan::New(p))
        }
        Err(error) => {
            tx.rollback().map_err(Fault::poison)?;
            Err(Fault::rolled_back(error))
        }
    }
}
// The original private catalog bytes stay local to the existing leased
// application profile. This name is never used as an active SQLite store.
const PRE_RUNTIME_BACKUP: &str = "catalog-v2.pre-runtime-backup.sqlite3";
#[cfg(feature = "provider-protocol-journal")]
const PRE_PROTOCOL_MODEL_BACKUP: &str = "catalog-v3.pre-protocol-model-v8-backup.sqlite3";
const PRE_TEAM_V2_BACKUP: &str = "catalog-v2.pre-team-backup.sqlite3";
const PRE_TEAM_V3_BACKUP: &str = "catalog-v3.pre-team-backup.sqlite3";
#[cfg(any(test, feature = "team-execution-rehearsal"))]
const PRE_TEAM_QUEUE_V4_BACKUP: &str = "catalog-v4.pre-team-queue-backup.sqlite3";
#[cfg(feature = "tool-execution-rehearsal")]
const PRE_TOOL_FIXTURE_V4_BACKUP: &str = "catalog-v4.pre-tool-fixture-backup.sqlite3";
#[cfg(feature = "tool-execution-rehearsal")]
const PRE_TOOL_FIXTURE_V5_BACKUP: &str = "catalog-v5.pre-tool-fixture-backup.sqlite3";
#[cfg(any(
    all(test, feature = "project-tool-product"),
    all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
    all(target_os = "linux", feature = "project-storage-readonly-support")
))]
const PRE_PROJECT_TOOL_V5_BACKUP: &str = "catalog-v5.pre-project-tool-product-backup.sqlite3";

fn no_backup_sidecars(path: &Path) -> Result<(), StoreError> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(StoreError::UnsafeStore)?;
    for suffix in ["-journal", "-wal", "-shm"] {
        match fs::symlink_metadata(path.with_file_name(format!("{name}{suffix}"))) {
            Ok(_) => return Err(StoreError::UnsafeStore),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn private_database_bytes(path: &Path) -> Result<Vec<u8>, StoreError> {
    use std::io::Read;
    check_file(path, false)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    let path_meta = fs::symlink_metadata(path)?;
    if !opened.is_file() || opened.len() != path_meta.len() || opened.len() > MAX_DB_BYTES {
        return Err(StoreError::UnsafeStore);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != path_meta.dev()
            || opened.ino() != path_meta.ino()
            || opened.nlink() != 1
            || opened.mode() & 0o077 != 0
        {
            return Err(StoreError::UnsafeStore);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if opened.file_attributes() & 0x400 != 0 {
            return Err(StoreError::UnsafeStore);
        }
    }
    let mut bytes = Vec::new();
    file.take(MAX_DB_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 != opened.len() {
        return Err(StoreError::UnsafeStore);
    }
    check_file(path, false)?;
    Ok(bytes)
}

/// The sole catalog owner's IMMEDIATE transaction is held and has not
/// changed any pages. No WAL or rollback journal is admitted for raw-copy
/// backup. Existing exact verified backups can follow known rollback;
/// mismatching files/links are never adopted, removed or overwritten.
fn verified_schema_backup(
    root: &Path,
    state: &Catalog,
    head: Head,
    version: i64,
    backup_name: &str,
) -> Result<(), StoreError> {
    use std::io::Write;
    let root_meta = fs::symlink_metadata(root)?;
    if !root_meta.is_dir() || root_meta.file_type().is_symlink() {
        return Err(StoreError::UnsafeStore);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if root_meta.mode() & 0o077 != 0 {
            return Err(StoreError::UnsafeStore);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if root_meta.file_attributes() & 0x400 != 0 {
            return Err(StoreError::UnsafeStore);
        }
    }
    let source = root.join(DB);
    let backup = root.join(backup_name);
    no_backup_sidecars(&source)?;
    no_backup_sidecars(&backup)?;
    let bytes = private_database_bytes(&source)?;
    let backup_exists = check_file(&backup, true)?;
    // A pre-existing Windows file could be a hard link to the source.
    // Stable Rust's file metadata here cannot prove the link count. Do
    // not adopt such a backup, even when it currently matches the source.
    #[cfg(windows)]
    if backup_exists {
        return Err(StoreError::UnsafeStore);
    }
    if !backup_exists {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000);
        }
        let mut output = options.open(&backup)?;
        output.write_all(&bytes)?;
        output.sync_all()?;
        drop(output);
    }
    if private_database_bytes(&backup)? != bytes {
        return Err(StoreError::UnsafeStore);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if fs::symlink_metadata(&backup)?.mode() & 0o777 != 0o600 {
            return Err(StoreError::UnsafeStore);
        }
    }
    let mut sync_options = OpenOptions::new();
    sync_options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        sync_options.custom_flags(0x0020_0000);
    }
    let sync_file = sync_options.open(&backup)?;
    if !sync_file.metadata()?.is_file() {
        return Err(StoreError::UnsafeStore);
    }
    sync_file.sync_all()?;
    drop(sync_file);
    #[cfg(unix)]
    fs::File::open(root)?.sync_all()?;
    let backup_conn = Connection::open_with_flags(
        &backup,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    backup_conn.pragma_update(None, "trusted_schema", "OFF")?;
    let app: i64 = backup_conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    if app != APP_ID || schema_version(&backup_conn)? != version {
        return Err(StoreError::CorruptState);
    }
    verify_schema(&backup_conn, version)?;
    check_health(&backup_conn)?;
    let (copied, copied_head) = reconstruct(&backup_conn)?;
    if &copied != state || copied_head != head {
        return Err(StoreError::CorruptState);
    }
    drop(backup_conn);
    no_backup_sidecars(&backup)?;
    no_backup_sidecars(&source)?;
    if private_database_bytes(&backup)? != bytes || private_database_bytes(&source)? != bytes {
        return Err(StoreError::UnsafeStore);
    }
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
mod project_storage_readonly;
#[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
pub use service::ProjectStorageReadback;
#[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
pub use service::{
    ProjectStorageMigrationApproval, ProjectStorageMigrationPreview,
    ProjectStorageMigrationReceipt, ProjectStorageMigrationView,
};

#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub use pixh_project::LiveGrantObservation;
#[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
pub use project_storage_readonly::CompatibleV7OpenKind;
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub use service::{
    ActualProjectLocalReadResult, ConsumedProjectDisclosureProductArm,
    ConsumedProjectInitialProductArm, FreshProjectDisclosureProductArm,
    FreshProjectInitialProductArm, FreshProjectLocalReadArm, ProjectContinuationTerminalReceipt,
    ProjectContinuationTerminalStatus, ProjectDisclosureDenied, ProjectDisclosurePreparationTicket,
    ProjectDisclosureProductDecision, ProjectDisclosureProductReview, ProjectDisclosureProductStep,
    ProjectDisclosureProductTicket, ProjectDisclosureReviewView, ProjectInitialProductTicket,
    ProjectLocalProductChallenge, ProjectLocalProductDecision, ProjectLocalProductDecisionOutcome,
    ProjectLocalResultReady,
};
#[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
pub use service::{CompatibleV7OpenApproval, CompatibleV7OpenPreview, CompatibleV7OpenView};
#[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
pub use service::{NativeV7Startup, NativeV7StartupPreview, NativeV7StartupView};
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub use service::{ProjectInitialProductModeView, ProjectReactivationSnapshot};
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub use service::{
    ProjectProductFinalText, ProjectProductPolicyView, ProjectProductStage, ProjectProductStatus,
};
#[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
pub use service::{
    ProjectResultReviewDecision, ProjectResultReviewPreview, ProjectResultReviewReceipt,
    ProjectResultReviewView,
};

struct CatalogStore {
    conn: Connection,
    state: Catalog,
    head: Head,
    poisoned: bool,
    profile: HostProfile,
    #[cfg(feature = "provider-protocol-journal")]
    protocol_worker_claim: Option<std::sync::Arc<()>>,
    #[cfg(feature = "team-profile-set-activation")]
    team_profile_set_lock: bool,
    #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
    initial_fixture: Option<std::sync::Arc<project_fixture_custody::FixtureCustody>>,
    #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
    project_storage_readonly: Option<project_storage_readonly::ProjectStorageReadOnlyCustody>,
    #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
    project_migration_sealed: bool,
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
    project_storage_compatible: Option<project_storage_readonly::CompatibleV7Custody>,
}
impl CatalogStore {
    fn open(profile: HostProfile) -> Result<Self, StoreError> {
        Self::open_mode(profile, false)
    }
    fn open_mode(profile: HostProfile, admit_body_migration: bool) -> Result<Self, StoreError> {
        Self::open_version(
            profile,
            if admit_body_migration {
                OpenMode::Body
            } else {
                OpenMode::Ordinary
            },
        )
    }
    fn open_version(profile: HostProfile, mode: OpenMode) -> Result<Self, StoreError> {
        #[cfg(feature = "provider-protocol-journal")]
        if mode == OpenMode::ProtocolModel {
            check_file(&profile.root().join(DB), false)?;
        }
        ensure_db(profile.root())?;
        let mut conn = Connection::open_with_flags(
            profile.root().join(DB),
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_millis(500))?;
        setup(&mut conn, mode)?;
        let (state, head) = reconstruct(&conn)?;
        check_file(&profile.root().join(DB), false)?;
        check_sidecars(profile.root())?;
        Ok(Self {
            conn,
            state,
            head,
            poisoned: false,
            profile,
            #[cfg(feature = "provider-protocol-journal")]
            protocol_worker_claim: None,
            #[cfg(feature = "team-profile-set-activation")]
            team_profile_set_lock: false,
            #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
            initial_fixture: None,
            #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
            project_storage_readonly: None,
            #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
            project_migration_sealed: false,
            #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
            project_storage_compatible: None,
        })
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
    fn open_project_storage_readonly(profile: HostProfile) -> Result<Self, StoreError> {
        let project_storage_readonly::VerifiedReadOnlyProjectStorage {
            profile,
            conn,
            state,
            head,
            custody,
        } = project_storage_readonly::VerifiedReadOnlyProjectStorage::open(profile)?;
        Ok(Self {
            profile,
            conn,
            state,
            head,
            poisoned: false,
            #[cfg(feature = "provider-protocol-journal")]
            protocol_worker_claim: None,
            #[cfg(feature = "team-profile-set-activation")]
            team_profile_set_lock: false,
            #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
            initial_fixture: None,
            project_storage_readonly: Some(custody),
            #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
            project_migration_sealed: false,
            #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
            project_storage_compatible: None,
        })
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
    fn compatible_v7_team(&self) -> bool {
        self.project_storage_compatible
            .as_ref()
            .is_some_and(|custody| custody.team_compatible())
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-model"))]
    fn compatible_v7_model(&self) -> bool {
        self.project_storage_compatible
            .as_ref()
            .is_some_and(|custody| custody.model_compatible())
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    fn compatible_v7_project_initial(&self) -> bool {
        self.project_storage_compatible
            .as_ref()
            .is_some_and(|custody| custody.project_initial())
    }
    fn write_mode(&self) -> Result<CatalogWriteMode, StoreError> {
        #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
        if self.project_migration_sealed {
            return Err(StoreError::MigrationRequired);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
        if self.project_storage_readonly.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
        if let Some(custody) = self.initial_fixture.as_ref() {
            custody.check(self.profile.root())?;
            #[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
            if custody.continuation() {
                return Ok(CatalogWriteMode::ContinuationFixture);
            }
            #[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
            if custody.local_read() {
                return Ok(CatalogWriteMode::LocalReadFixture);
            }
            return Ok(CatalogWriteMode::InitialFixture);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
        if let Some(custody) = self.project_storage_compatible.as_ref() {
            #[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
            if custody.project_recovery() {
                return Ok(CatalogWriteMode::CompatibleV7ProjectRecovery);
            }
            #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
            if custody.project_initial() {
                return Ok(CatalogWriteMode::CompatibleV7ProjectInitial);
            }
            #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-team"))]
            if custody.team_compatible() {
                return Ok(CatalogWriteMode::CompatibleV7Team);
            }
            #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-model"))]
            if custody.model_compatible() {
                return Ok(CatalogWriteMode::CompatibleV7Model);
            }
            let _ = custody;
            return Ok(CatalogWriteMode::CompatibleV7Local);
        }
        Ok(CatalogWriteMode::Ordinary)
    }
    fn available(&self) -> Result<(), StoreError> {
        if self.poisoned {
            return Err(StoreError::Unavailable);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
        if self.project_migration_sealed {
            return Err(StoreError::MigrationRequired);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
        if let Some(custody) = self.project_storage_readonly.as_ref() {
            custody.verify_nodes(&self.profile)?;
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
        if let Some(custody) = self.project_storage_compatible.as_ref() {
            custody.verify_nodes(&self.profile)?;
        }
        Ok(())
    }
    fn execute(
        &mut self,
        requested: Option<RequestId>,
        expected: u64,
        build: impl FnOnce(&Catalog) -> Result<Record, StoreError>,
        local_only: bool,
    ) -> Result<CommitReceipt, StoreError> {
        self.execute_with_authority(
            requested,
            expected,
            build,
            local_only,
            CatalogExecutionAuthority::Ordinary,
        )
    }

    #[cfg(feature = "team-profile-set-mixed-wave")]
    fn execute_verified_team_set_record(
        &mut self,
        expected: u64,
        record: TeamSetJournalRecord,
    ) -> Result<CommitReceipt, StoreError> {
        if !self.team_profile_set_lock {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let (record, local_only) = match record {
            TeamSetJournalRecord::Queue(queue) => (Record::TeamQueue(queue), true),
            TeamSetJournalRecord::Arm(arm) => (Record::TeamArm(arm), false),
            TeamSetJournalRecord::Settlement(settlement) => {
                if matches!(&settlement, TeamSettlement::Review { .. }) {
                    return Err(StoreError::CapabilitiesDisabled);
                }
                (Record::TeamSettlement(settlement), true)
            }
        };
        self.execute_with_authority(
            None,
            expected,
            |_| Ok(record),
            local_only,
            CatalogExecutionAuthority::VerifiedTeamSet,
        )
    }

    fn execute_with_authority(
        &mut self,
        requested: Option<RequestId>,
        expected: u64,
        build: impl FnOnce(&Catalog) -> Result<Record, StoreError>,
        local_only: bool,
        authority: CatalogExecutionAuthority,
    ) -> Result<CommitReceipt, StoreError> {
        #[cfg(not(feature = "team-profile-set-activation"))]
        let _ = authority;
        self.available()?;
        #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
        if self.project_storage_readonly.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if let Err(e) = reject_legacy(self.profile.root())
            .and_then(|_| check_file(&self.profile.root().join(DB), false))
            .and_then(|_| check_sidecars(self.profile.root()))
        {
            self.poisoned = true;
            return Err(e);
        }
        let mode = match self.write_mode() {
            Ok(mode) => mode,
            Err(error) => {
                self.poisoned = true;
                return Err(error);
            }
        };
        #[cfg(feature = "team-profile-set-activation")]
        let set_locked = self.team_profile_set_lock;
        #[cfg(feature = "team-profile-set-activation")]
        let build = |state: &Catalog| {
            let record = build(state)?;
            // This read-only set claim has no generic dispatch authority.
            // Allow only local Team edits/bindings and historical review.
            let permitted = match authority {
                CatalogExecutionAuthority::Ordinary => {
                    !set_locked
                        || matches!(
                            &record,
                            Record::Team(_)
                                | Record::TeamMemberProfile(_)
                                | Record::TeamSettlement(team_dispatch::Settlement::Review { .. })
                        )
                }
                #[cfg(feature = "team-profile-set-mixed-wave")]
                CatalogExecutionAuthority::VerifiedTeamSet => {
                    set_locked
                        && matches!(
                            &record,
                            Record::TeamQueue(_)
                                | Record::TeamArm(_)
                                | Record::TeamSettlement(
                                    TeamSettlement::Cancel { .. }
                                        | TeamSettlement::End { .. }
                                        | TeamSettlement::Complete { .. }
                                )
                        )
                }
            };
            if !permitted {
                return Err(StoreError::CapabilitiesDisabled);
            }
            Ok(record)
        };
        let result = transact(
            &mut self.conn,
            &self.state,
            self.head,
            requested,
            expected,
            build,
            CatalogWritePolicy { mode, local_only },
        );
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
        if let Some(custody) = self.project_storage_compatible.as_mut() {
            let (state, head) = match &result {
                Ok(Plan::New(p)) => (&p.next, p.head),
                _ => (&self.state, self.head),
            };
            if custody
                .refresh(&self.profile, &self.conn, state, head)
                .is_err()
            {
                self.poisoned = true;
                return Err(StoreError::OutcomeUnknown);
            }
        }
        match result {
            Ok(Plan::Duplicate(r)) => Ok(r),
            Ok(Plan::New(p)) => {
                self.state = p.next;
                self.head = p.head;
                Ok(p.receipt)
            }
            Err(fault) => {
                self.poisoned |= fault.poison;
                Err(fault.error)
            }
        }
    }
    /// Native consent already collected by the host; no second actor/lease.
    /// A v2 catalog receives a verified private backup before any migration.
    #[cfg(feature = "provider-profile-metadata")]
    fn enable_body_runtime(&mut self, expected: u64) -> Result<(), StoreError> {
        self.enable_catalog_schema(expected, OpenMode::Body)
    }
    /// Local team admission only, after explicit native consent. Both upgrades
    /// (if necessary) share the existing leased owner and one transaction.
    fn enable_team_catalog_schema(&mut self, expected: u64) -> Result<(), StoreError> {
        self.enable_catalog_schema(expected, OpenMode::Team)
    }
    fn enable_catalog_schema(&mut self, expected: u64, target: OpenMode) -> Result<(), StoreError> {
        self.enable_catalog_schema_authorized(expected, target, SchemaMigrationAuthority::Existing)
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
    fn migrate_project_storage_authorized(
        &mut self,
        expected: u64,
        expected_head: Head,
        custody: &project_storage_readonly::ProjectStorageMigrationCustody,
    ) -> Result<(), StoreError> {
        self.available()?;
        if !matches!(self.write_mode()?, CatalogWriteMode::Ordinary)
            || schema_version(&self.conn)? != TEAM_QUEUE_VERSION
            || self.head != expected_head
            || self.state.revision != expected
            || expected_head.revision != expected
        {
            return Err(StoreError::RevisionConflict);
        }
        if let Err(error) = custody.verify_precommit(&self.profile) {
            self.poisoned = true;
            return Err(error);
        }
        let result = self.enable_catalog_schema_authorized(
            expected,
            OpenMode::ProjectToolProduct,
            SchemaMigrationAuthority::ExplicitV5Project,
        );
        if let Err(error) = result {
            if !matches!(schema_version(&self.conn), Ok(TEAM_QUEUE_VERSION)) {
                self.project_migration_sealed = true;
                self.poisoned = true;
                return Err(StoreError::OutcomeUnknown);
            }
            if self.poisoned {
                self.project_migration_sealed = true;
            }
            return Err(error);
        }
        // No further command may use the transitioned writable connection.
        // The explicit caller must join this actor and reopen read-only.
        self.project_migration_sealed = true;
        let verified = (|| {
            if schema_version(&self.conn)? != PRODUCT_TOOL_VERSION
                || self.head != expected_head
                || self.state.revision != expected
            {
                return Err(StoreError::CorruptState);
            }
            custody.verify_committed(&self.profile, &self.conn, self.head)
        })();
        if verified.is_err() {
            self.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        Ok(())
    }
    fn enable_catalog_schema_authorized(
        &mut self,
        expected: u64,
        target: OpenMode,
        authority: SchemaMigrationAuthority,
    ) -> Result<(), StoreError> {
        #[cfg(feature = "team-profile-set-activation")]
        if self.team_profile_set_lock {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
        let explicit_project = matches!(authority, SchemaMigrationAuthority::ExplicitV5Project);
        #[cfg(not(all(target_os = "linux", feature = "project-storage-migration")))]
        let explicit_project = false;
        let _ = (authority, explicit_project);
        #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-compat"))]
        if self.project_storage_compatible.is_some() {
            let permitted = target == OpenMode::Team;
            #[cfg(all(target_os = "linux", feature = "project-storage-ordinary-model"))]
            let permitted = permitted || (target == OpenMode::Body && self.compatible_v7_model());
            #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
            let permitted =
                permitted || (target == OpenMode::Body && self.compatible_v7_project_initial());
            if !permitted || schema_version(&self.conn)? != PRODUCT_TOOL_VERSION {
                return Err(StoreError::CapabilitiesDisabled);
            }
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
        if self.project_migration_sealed {
            return Err(StoreError::MigrationRequired);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
        if self.project_storage_readonly.is_some() || target == OpenMode::ProjectStorageReadonly {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(any(
            all(test, feature = "project-tool-product"),
            all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
            all(target_os = "linux", feature = "project-storage-migration")
        ))]
        if target == OpenMode::ProjectToolProduct
            && !cfg!(test)
            && !self.write_mode()?.initial_fixture()
            && !explicit_project
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
        if explicit_project
            && (target != OpenMode::ProjectToolProduct
                || !matches!(self.write_mode()?, CatalogWriteMode::Ordinary)
                || schema_version(&self.conn)? != TEAM_QUEUE_VERSION)
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
        {
            let mode = self.write_mode()?;
            if mode.initial_fixture()
                && !matches!(
                    (schema_version(&self.conn)?, target),
                    (VERSION, OpenMode::Team)
                        | (TEAM_VERSION, OpenMode::TeamQueue)
                        | (TEAM_QUEUE_VERSION, OpenMode::ProjectToolProduct)
                        | (PRODUCT_TOOL_VERSION, OpenMode::Body | OpenMode::Team)
                )
            {
                return Err(StoreError::CapabilitiesDisabled);
            }
        }
        let target_version = match target {
            OpenMode::Body => BODY_VERSION,
            OpenMode::Team => TEAM_VERSION,
            #[cfg(feature = "provider-protocol-journal")]
            OpenMode::ProtocolModel => PROTOCOL_MODEL_VERSION,
            #[cfg(any(test, feature = "team-execution-rehearsal"))]
            OpenMode::TeamQueue => TEAM_QUEUE_VERSION,
            #[cfg(feature = "tool-execution-rehearsal")]
            OpenMode::ToolFixture => TOOL_FIXTURE_VERSION,
            #[cfg(any(
                all(test, feature = "project-tool-product"),
                all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
                all(target_os = "linux", feature = "project-storage-migration")
            ))]
            OpenMode::ProjectToolProduct => PRODUCT_TOOL_VERSION,
            OpenMode::Ordinary => return Err(StoreError::InvalidInput),
            #[cfg(all(target_os = "linux", feature = "project-storage-readonly-support"))]
            OpenMode::ProjectStorageReadonly => return Err(StoreError::InvalidInput),
        };
        self.available()?;
        if self.head.revision != expected || self.state.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        if self.state.desks.values().any(|desk| {
            desk.workspace
                .list()
                .any(|run| run.phase != RunPhase::Closed)
        }) {
            return Err(StoreError::Unavailable);
        }
        let result = (|| -> Result<(), Fault> {
            let root = self.profile.root();
            reject_legacy(root)
                .and_then(|_| check_file(&root.join(DB), false))
                .and_then(|_| check_sidecars(root))
                .map_err(Fault::poison)?;
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(Fault::poison)?;
            let staged = (|| -> Result<bool, StoreError> {
                let version = schema_version(&tx)?;
                #[cfg(all(target_os = "linux", feature = "project-storage-migration"))]
                if explicit_project && version != TEAM_QUEUE_VERSION {
                    return Err(StoreError::UnsupportedSchema);
                }
                verify_schema(&tx, version)?;
                check_health(&tx)?;
                let (before, head) = reconstruct(&tx)?;
                if before != self.state || head != self.head {
                    return Err(StoreError::CorruptState);
                }
                if version == target_version
                    || (target == OpenMode::Body && has_body_schema(version))
                    || (target == OpenMode::Team && has_team_schema(version))
                {
                    return Ok(false);
                }
                let backup_name = match (target, version) {
                    (OpenMode::Body, VERSION) => PRE_RUNTIME_BACKUP,
                    #[cfg(feature = "provider-protocol-journal")]
                    (OpenMode::ProtocolModel, BODY_VERSION) => PRE_PROTOCOL_MODEL_BACKUP,
                    (OpenMode::Team, VERSION) => PRE_TEAM_V2_BACKUP,
                    (OpenMode::Team, BODY_VERSION) => PRE_TEAM_V3_BACKUP,
                    #[cfg(any(test, feature = "team-execution-rehearsal"))]
                    (OpenMode::TeamQueue, TEAM_VERSION) => PRE_TEAM_QUEUE_V4_BACKUP,
                    #[cfg(feature = "tool-execution-rehearsal")]
                    (OpenMode::ToolFixture, TEAM_VERSION) => PRE_TOOL_FIXTURE_V4_BACKUP,
                    #[cfg(feature = "tool-execution-rehearsal")]
                    (OpenMode::ToolFixture, TEAM_QUEUE_VERSION) => PRE_TOOL_FIXTURE_V5_BACKUP,
                    #[cfg(any(
                        all(test, feature = "project-tool-product"),
                        all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
                        all(target_os = "linux", feature = "project-storage-migration")
                    ))]
                    (OpenMode::ProjectToolProduct, TEAM_QUEUE_VERSION) => {
                        PRE_PROJECT_TOOL_V5_BACKUP
                    }
                    _ => return Err(StoreError::UnsupportedSchema),
                };
                verified_schema_backup(root, &before, head, version, backup_name)?;
                if version == VERSION {
                    stage_body_migration(&tx)?;
                }
                if target == OpenMode::Team {
                    stage_team_migration(&tx)?;
                }
                #[cfg(feature = "provider-protocol-journal")]
                if target == OpenMode::ProtocolModel {
                    tx.pragma_update(None, "user_version", PROTOCOL_MODEL_VERSION)?;
                    verify_schema(&tx, PROTOCOL_MODEL_VERSION)?;
                }
                #[cfg(any(test, feature = "team-execution-rehearsal"))]
                if target == OpenMode::TeamQueue {
                    stage_team_queue_migration(&tx)?;
                }
                #[cfg(feature = "tool-execution-rehearsal")]
                if target == OpenMode::ToolFixture {
                    stage_tool_fixture_migration(&tx)?;
                }
                #[cfg(any(
                    all(test, feature = "project-tool-product"),
                    all(target_os = "linux", feature = "project-initial-e2e-rehearsal"),
                    all(target_os = "linux", feature = "project-storage-migration")
                ))]
                if target == OpenMode::ProjectToolProduct {
                    stage_project_tool_product_migration(&tx)?;
                }
                let (after, after_head) = reconstruct(&tx)?;
                if after != before || after_head != head || schema_version(&tx)? != target_version {
                    return Err(StoreError::CorruptState);
                }
                Ok(true)
            })();
            match staged {
                Ok(true) => {
                    tx.commit()
                        .map_err(|_| Fault::poison(StoreError::OutcomeUnknown))?;
                    let verify = (|| -> Result<(), StoreError> {
                        verify_schema(&self.conn, target_version)?;
                        if schema_version(&self.conn)? != target_version {
                            return Err(StoreError::CorruptState);
                        }
                        check_health(&self.conn)?;
                        let (after, head) = reconstruct(&self.conn)?;
                        if after != self.state || head != self.head {
                            return Err(StoreError::CorruptState);
                        }
                        check_file(&root.join(DB), false)?;
                        no_backup_sidecars(&root.join(DB))?;
                        Ok(())
                    })();
                    verify.map_err(|_| Fault::poison(StoreError::OutcomeUnknown))
                }
                Ok(false) => {
                    tx.rollback().map_err(Fault::poison)?;
                    Ok(())
                }
                Err(error) => {
                    tx.rollback()
                        .map_err(|_| Fault::poison(StoreError::OutcomeUnknown))?;
                    Err(Fault::rolled_back(error))
                }
            }
        })();
        match result {
            Ok(()) => Ok(()),
            Err(fault) => {
                self.poisoned |= fault.poison;
                Err(fault.error)
            }
        }
    }
    fn into_profile(self) -> HostProfile {
        let Self { conn, profile, .. } = self;
        drop(conn);
        profile
    }
}

#[cfg(feature = "provider-profile-metadata")]
mod provider_profiles;
#[cfg(feature = "provider-profile-metadata")]
pub use provider_profiles::{
    ApprovedAnthropicMetadata, ApprovedProviderMetadata, ProfileMode, ProfileState,
    ProtocolMigrationPlan, ProtocolMigrationReceipt, ProtocolProviderMetadata,
    ProtocolProviderSnapshot, ProtocolProviderSummary, ProviderCatalog, ProviderCommit,
    ProviderCredentialPolicy, ProviderProtocol, ProviderSnapshot, ProviderSummary,
    ProviderTransport, ProviderVersion,
};
mod model;
#[cfg(feature = "provider-protocol-journal")]
mod protocol_model;
pub use model::{ModelBinding, ModelContext, ModelEndReason, ModelReadback, ModelSelection};
#[cfg(feature = "provider-protocol-journal")]
pub use protocol_model::{Binding as ProtocolModelBinding, ProtocolModelReadback};
#[cfg(feature = "provider-protocol-journal")]
pub use service::{
    NativeProtocolStartup, ProtocolModelAdmissionPreview, ProtocolModelAdmissionRequest,
    ProtocolModelMigrationPreview, ProtocolModelRecoveryPreview, ProtocolModelSetupState,
    ProtocolModelStorage, ProtocolWorkerAuthorization, ProtocolWorkerClaim,
};
pub mod purge;
mod transcript;
pub use transcript::{
    MAX_REPLY_BODY_BYTES, MAX_TRANSCRIPT_PAGE, MAX_TRANSCRIPT_PAGE_TEXT_BYTES,
    MAX_TRANSCRIPT_TEXT_BYTES, MAX_USER_BODY_BYTES, TranscriptEntry, TranscriptPage,
    TranscriptRead, TranscriptReference, TranscriptScope, TranscriptWindow, TranscriptWindowRead,
};
mod team;
pub use pixh_team as team_domain;
pub use team::{TeamAction, TeamCommit};
mod service;
pub use service::{
    CatalogActor, CommittedTransition, HostAuthority, HostCapabilities, HostService, HostSnapshot,
    SnapshotRun, SnapshotWorkspace, TeamCatalogSetupState,
};
#[cfg(feature = "team-profile-set-activation")]
pub use service::{
    ClaimedTeamProfileSet, TeamProfileSetActivation, TeamProfileSetReadWitness,
    TeamProfileSetReadback, TeamProfileSetWorkerClaim,
};
#[cfg(feature = "provider-profile-metadata")]
pub use service::{ModelRuntimeSetupState, PriorModelRecoveryCandidate};
#[cfg(feature = "provider-protocol-activation")]
pub use service::{
    ProtocolActorChangePreview, ProtocolActorChangeReceipt, ProtocolActorMigrationPreview,
    ProtocolActorOperation,
};
#[cfg(feature = "tool-execution-rehearsal")]
pub use service::{SyntheticFixtureDecision, ToolFixtureReadback};
pub type HostError = StoreError;

#[cfg(all(
    test,
    feature = "provider-protocol-journal",
    feature = "project-tool-product",
    feature = "team-execution-product"
))]
mod unified_read_candidate;
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        process::{Command as ProcessCommand, Stdio},
        sync::atomic::{AtomicU64, Ordering},
        thread,
        time::Instant,
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let temp = std::env::temp_dir().canonicalize().unwrap();
            loop {
                let path = temp.join(format!(
                    "pixh-catalog-fixture-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                let builder = {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::DirBuilderExt;
                        let mut b = fs::DirBuilder::new();
                        b.mode(0o700);
                        b
                    }
                    #[cfg(not(unix))]
                    {
                        fs::DirBuilder::new()
                    }
                };
                match builder.create(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("fixture unavailable: {e}"),
                }
            }
        }
        fn profile(&self) -> HostProfile {
            HostProfile::open(&self.0).unwrap()
        }
        fn store(&self) -> CatalogStore {
            CatalogStore::open(self.profile()).unwrap()
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn wid(n: u64) -> WorkspaceId {
        WorkspaceId::new(n).unwrap()
    }
    fn epoch(n: u64) -> WorkspaceEpoch {
        WorkspaceEpoch::new(n).unwrap()
    }
    fn rid(n: u64) -> RequestId {
        RequestId::new(n).unwrap()
    }
    fn key(w: u64, e: u64, r: u64) -> RunKey {
        RunKey {
            workspace: wid(w),
            epoch: epoch(e),
            run: RunId::new(r).unwrap(),
        }
    }
    fn create(s: &mut CatalogStore, n: u64, title: &str) {
        let rev = s.head.revision;
        s.execute(
            None,
            rev,
            |_| {
                Ok(Record::Create {
                    workspace: wid(n),
                    epoch: epoch(1),
                    capacity: 2,
                    title: title.into(),
                })
            },
            false,
        )
        .unwrap();
    }
    fn queue(s: &mut CatalogStore, k: RunKey) {
        let rev = s.head.revision;
        s.execute(
            None,
            rev,
            |state| state.core_record(Command::Queue(k)),
            false,
        )
        .unwrap();
    }

    #[test]
    fn multiworkspace_global_cas_selection_local_ids_and_reopen() {
        let scratch = Scratch::new();
        let (mut service, auth) =
            HostService::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert_eq!(
            service
                .create_workspace(&auth, 0, wid(1), epoch(2), "Alpha", 1)
                .unwrap(),
            1
        );
        assert_eq!(
            service
                .create_workspace(&auth, 1, wid(2), epoch(3), "Beta", 1)
                .unwrap(),
            2
        );
        let a = service.queue_local(&auth, wid(1), epoch(2), 2).unwrap();
        assert_eq!(a.revision, 3);
        assert_eq!(a.runs[0].id, "1");
        assert!(matches!(
            service.queue_local(&auth, wid(2), epoch(3), 2),
            Err(StoreError::RevisionConflict)
        ));
        let b = service.queue_local(&auth, wid(2), epoch(3), 3).unwrap();
        assert_eq!(b.runs[1].id, "2");
        assert!(matches!(
            service.cancel_queued_local(&auth, key(1, 3, 1), 4),
            Err(StoreError::Core(CoreError::ScopeMismatch))
        ));
        let c = service.cancel_queued_local(&auth, key(1, 2, 1), 4).unwrap();
        assert_eq!(c.runs[0].phase, "closed");
        assert_eq!(c.runs[1].phase, "queued");
        assert_eq!(service.select_workspace(&auth, 5, Some(wid(2))).unwrap(), 6);
        let before = service.snapshot(&auth).unwrap();
        drop(service);
        let (service, auth) =
            HostService::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert_eq!(service.snapshot(&auth).unwrap(), before);
        assert_eq!(before.selected_workspace_id.as_deref(), Some("2"));
    }
    #[test]
    fn exact_request_duplicate_reopen_does_not_reissue_dispatch_intent() {
        let scratch = Scratch::new();
        let (mut s, a) = HostService::open(scratch.profile(), HostCapabilities::default()).unwrap();
        s.create_workspace(&a, 0, wid(1), epoch(1), "Desk", 1)
            .unwrap();
        let k = key(1, 1, 1);
        s.apply_command_with_id(&a, rid(100), 1, 0, Command::Queue(k))
            .unwrap();
        let launch = s
            .apply_command_with_id(&a, rid(101), 2, 1, Command::ArmDispatch(k))
            .unwrap();
        assert!(matches!(launch.intent, Some(Intent::Launch { .. })));
        assert!(matches!(
            s.apply_command_with_id(&a, rid(101), 2, 1, Command::RequestCancel(k)),
            Err(StoreError::RequestConflict)
        ));
        drop(s);
        let (mut s, a) = HostService::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let retry = s
            .apply_command_with_id(&a, rid(101), 2, 1, Command::ArmDispatch(k))
            .unwrap();
        assert_eq!(retry.disposition, Disposition::AlreadyCommitted);
        assert_eq!(retry.intent, None);
        assert_eq!(retry.revision, 3);
        assert_eq!(s.snapshot(&a).unwrap().runs[0].phase, "dispatch-uncertain");
        assert!(matches!(
            s.cancel_queued_local(&a, k, 3),
            Err(StoreError::Core(CoreError::InvalidPhase))
        ));
    }
    #[test]
    fn hash_chain_detects_valid_shape_payload_change() {
        let scratch = Scratch::new();
        let mut s = scratch.store();
        create(&mut s, 1, "Alpha");
        let new = encode_record(&Record::Create {
            workspace: wid(1),
            epoch: epoch(1),
            capacity: 2,
            title: "Other".into(),
        });
        s.conn
            .execute("UPDATE request_journal SET payload=?1 WHERE seq=1", [new])
            .unwrap();
        drop(s);
        assert!(matches!(
            CatalogStore::open(scratch.profile()),
            Err(StoreError::CorruptState)
        ));
    }
    #[test]
    fn sql_failure_poison_does_not_publish_state() {
        let scratch = Scratch::new();
        let mut s = scratch.store();
        create(&mut s, 1, "Desk");
        s.conn.execute_batch("CREATE TRIGGER fixture_failure BEFORE INSERT ON request_journal BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert!(matches!(
            s.execute(
                None,
                1,
                |c| c.core_record(Command::Queue(key(1, 1, 1))),
                false
            ),
            Err(StoreError::Sql(_))
        ));
        assert!(matches!(s.available(), Err(StoreError::Unavailable)));
        assert_eq!(s.state.revision, 1);
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM request_journal", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
    #[test]
    fn actor_owns_single_profile_and_returns_durable_local_snapshot() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert!(HostProfile::open(&scratch.0).is_err());
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 1)
            .unwrap();
        let snap = actor.queue_local(wid(1), epoch(1), 1).unwrap();
        assert_eq!(snap.runs[0].phase, "queued");
        let after = actor.cancel_queued_local(key(1, 1, 1), 2).unwrap();
        assert_eq!(after.runs[0].phase, "closed");
        actor.shutdown().unwrap();
        let s = scratch.store();
        assert_eq!(s.head.revision, 3);
    }
    #[test]
    fn title_utf16_bound_and_global_duplicate_run_refuse() {
        let scratch = Scratch::new();
        let mut s = scratch.store();
        assert!(matches!(
            s.execute(
                None,
                0,
                |_| Ok(Record::Create {
                    workspace: wid(1),
                    epoch: epoch(1),
                    capacity: 1,
                    title: "😀".repeat(129)
                }),
                false
            ),
            Err(StoreError::InvalidInput)
        ));
        create(&mut s, 1, "One");
        create(&mut s, 2, "Two");
        queue(&mut s, key(1, 1, 7));
        assert!(matches!(
            s.execute(
                None,
                3,
                |c| c.core_record(Command::Queue(key(2, 2, 7))),
                false
            ),
            Err(StoreError::Core(CoreError::ScopeMismatch))
        ));
        assert!(matches!(
            s.execute(
                None,
                3,
                |c| c.core_record(Command::Queue(key(2, 1, 7))),
                false
            ),
            Err(StoreError::Core(CoreError::RunIdAlreadyUsed))
        ));
    }

    fn transcript_scope(w: u64, e: u64) -> TranscriptScope {
        TranscriptScope {
            workspace: wid(w),
            epoch: epoch(e),
        }
    }

    fn transcript_read(
        scope: TranscriptScope,
        revision: u64,
        after_revision: u64,
        limit: usize,
    ) -> TranscriptRead {
        TranscriptRead {
            scope,
            expected_revision: revision,
            after_revision,
            limit,
        }
    }

    #[test]
    fn actor_window_readback_preserves_append_revision_and_selection() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 1)
            .unwrap();
        let revision = actor.select_workspace(1, Some(wid(1))).unwrap();
        let scope = transcript_scope(1, 1);
        let receipt = actor
            .append_user_message_local(revision, scope, "first")
            .unwrap();
        let read = TranscriptWindowRead {
            scope,
            expected_revision: receipt.revision,
            before_revision: None,
            limit: 100,
        };
        let page = actor.read_transcript_window(read).unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].id, receipt.request_id.get().to_string());
        assert_eq!(page.tail.as_ref().unwrap().revision, receipt.revision);
        assert_eq!(page.entries[0].text, "first");
        assert_eq!(actor.snapshot().unwrap().revision, receipt.revision);
        let next = actor
            .append_user_message_local(receipt.revision, scope, "second")
            .unwrap();
        assert!(matches!(
            actor.read_transcript_window(read),
            Err(StoreError::RevisionConflict)
        ));
        assert_eq!(
            actor
                .read_transcript_window(TranscriptWindowRead {
                    expected_revision: next.revision,
                    ..read
                })
                .unwrap()
                .entries
                .len(),
            2
        );
        actor.shutdown().unwrap();
    }

    #[test]
    fn transcript_and_core_use_one_request_id_allocator_after_reopen() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 1)
            .unwrap();
        let scope = transcript_scope(1, 1);
        assert!(matches!(
            actor.append_user_message(rid(1), 1, scope, "collides with create"),
            Err(StoreError::RequestConflict)
        ));
        assert_eq!(
            actor
                .append_user_message(rid(100), 1, scope, "message")
                .unwrap()
                .revision,
            2
        );
        actor.shutdown().unwrap();

        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert_eq!(actor.queue_local(wid(1), epoch(1), 2).unwrap().revision, 3);
        assert!(matches!(
            actor.append_user_message(rid(101), 3, scope, "collides with queue"),
            Err(StoreError::RequestConflict)
        ));
        assert_eq!(
            actor
                .record_confirmed_reply(rid(102), 3, scope, rid(100), "confirmed")
                .unwrap()
                .revision,
            4
        );
        actor.shutdown().unwrap();
        let s = scratch.store();
        let mut stmt = s
            .conn
            .prepare("SELECT request_id FROM request_journal ORDER BY seq")
            .unwrap();
        let ids = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(ids, vec!["1", "100", "101", "102"]);
        assert_eq!(s.head.revision, 4);
        assert_eq!(s.head.entries, 4);
    }

    #[test]
    fn transcript_durable_exact_request_scopes_and_read_only_pages() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "One", 1)
            .unwrap();
        actor
            .create_workspace(1, wid(2), epoch(3), "Two", 1)
            .unwrap();
        let one = transcript_scope(1, 1);
        let two = transcript_scope(2, 3);
        let user = actor
            .append_user_message(rid(100), 2, one, " 你好\nhello ")
            .unwrap();
        assert_eq!(user.revision, 3);
        assert_eq!(user.intent, None);
        assert_eq!(user.disposition, Disposition::Committed);
        assert!(matches!(
            actor.append_user_message(rid(101), 2, one, "stale"),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.append_user_message(rid(101), 3, transcript_scope(1, 2), "stale epoch"),
            Err(StoreError::Core(CoreError::ScopeMismatch))
        ));
        assert!(matches!(
            actor.record_confirmed_reply(rid(101), 3, two, rid(100), "cross-scope"),
            Err(StoreError::InvalidInput)
        ));
        let answer = actor
            .record_confirmed_reply(rid(102), 3, one, rid(100), "confirmed text only")
            .unwrap();
        assert_eq!(answer.revision, 4);
        assert_eq!(answer.intent, None);
        assert!(matches!(
            actor.record_confirmed_reply(rid(103), 4, one, rid(100), "second reply"),
            Err(StoreError::RequestConflict)
        ));
        assert!(matches!(
            actor.record_confirmed_reply(rid(103), 4, one, rid(102), "not a user"),
            Err(StoreError::InvalidInput)
        ));
        assert!(matches!(
            actor.append_user_message(rid(100), 2, one, "changed retry"),
            Err(StoreError::RequestConflict)
        ));
        assert!(matches!(
            actor.append_user_message(rid(100), 2, two, " 你好\nhello "),
            Err(StoreError::RequestConflict)
        ));
        assert!(matches!(
            actor.append_user_message(rid(103), 4, one, ""),
            Err(StoreError::InvalidInput)
        ));
        assert!(matches!(
            actor.append_user_message(rid(103), 4, one, "a\0b"),
            Err(StoreError::InvalidInput)
        ));
        assert!(matches!(
            actor.append_user_message(rid(103), 4, one, &"😀".repeat(501)),
            Err(StoreError::Bound)
        ));
        assert_eq!(
            actor
                .append_user_message(rid(103), 4, two, &"😀".repeat(500))
                .unwrap()
                .revision,
            5
        );
        assert!(matches!(
            actor.read_transcript(transcript_read(one, 4, 0, 1)),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.read_transcript(transcript_read(one, 5, 5, 1)),
            Err(StoreError::InvalidInput)
        ));
        assert!(matches!(
            actor.read_transcript(transcript_read(one, 5, 0, 0)),
            Err(StoreError::InvalidInput)
        ));
        let first = actor
            .read_transcript(transcript_read(one, 5, 0, 1))
            .unwrap();
        assert_eq!(first.entries[0].id, "100");
        assert_eq!(first.entries[0].role, "user");
        assert_eq!(first.entries[0].text, " 你好\nhello ");
        assert_eq!(first.next_after_revision, Some(3));
        let next = actor
            .read_transcript(transcript_read(one, 5, 3, 1))
            .unwrap();
        assert_eq!(next.entries[0].id, "102");
        assert_eq!(next.entries[0].role, "assistant");
        assert_eq!(next.entries[0].reply_to.as_deref(), Some("100"));
        assert_eq!(next.next_after_revision, None);
        assert!(!format!("{first:?}").contains("hello"));
        assert_eq!(actor.snapshot().unwrap().revision, 5);
        actor.shutdown().unwrap();

        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let again = actor
            .append_user_message(rid(100), 2, one, " 你好\nhello ")
            .unwrap();
        assert_eq!(again.disposition, Disposition::AlreadyCommitted);
        assert_eq!(again.revision, 3);
        assert_eq!(again.intent, None);
        let again = actor
            .record_confirmed_reply(rid(102), 3, one, rid(100), "confirmed text only")
            .unwrap();
        assert_eq!(again.disposition, Disposition::AlreadyCommitted);
        assert_eq!(again.intent, None);
        assert_eq!(
            actor
                .read_transcript(transcript_read(one, 5, 0, 1))
                .unwrap(),
            first
        );
        assert_eq!(
            actor
                .read_transcript(transcript_read(one, 5, 3, 1))
                .unwrap(),
            next
        );
        assert_eq!(actor.snapshot().unwrap().revision, 5);
        actor.shutdown().unwrap();
        let store = scratch.store();
        assert_eq!(store.head.entries, 5);
        assert_eq!(store.head.revision, 5);
    }

    #[test]
    fn local_transcript_ids_are_host_owned_and_lost_ack_requires_readback() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(2), "One", 2)
            .unwrap();
        actor
            .create_workspace(1, wid(2), epoch(1), "Two", 2)
            .unwrap();
        let one = transcript_scope(1, 2);
        let two = transcript_scope(2, 1);
        assert!(matches!(
            actor.append_user_message_local(2, transcript_scope(1, 1), "wrong epoch"),
            Err(StoreError::Core(CoreError::ScopeMismatch))
        ));
        assert!(matches!(
            actor.append_user_message_local(1, one, "stale"),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.append_user_message_local(2, one, ""),
            Err(StoreError::InvalidInput)
        ));
        let receipt = actor
            .append_user_message_local(2, one, "confirmed input")
            .unwrap();
        assert_eq!(receipt.request_id.get(), 3);
        assert_eq!(receipt.revision, 3);
        assert_eq!(receipt.disposition, Disposition::Committed);
        assert_eq!(receipt.intent, None);
        assert!(matches!(
            actor.record_confirmed_reply_local(3, two, receipt.request_id, "wrong workspace"),
            Err(StoreError::InvalidInput)
        ));
        let answer = actor
            .record_confirmed_reply_local(
                3,
                one,
                receipt.request_id,
                "actual confirmed native reply",
            )
            .unwrap();
        assert_eq!(answer.request_id.get(), 4);
        assert_eq!(answer.revision, 4);
        assert_eq!(answer.intent, None);
        assert!(matches!(
            actor.record_confirmed_reply_local(4, one, receipt.request_id, "duplicate reply"),
            Err(StoreError::RequestConflict)
        ));
        // Same single actor, real mailbox and transaction, but the caller
        // no longer receives acknowledgement. FIFO snapshot waits behind it.
        actor
            .abandon_local_message_ack_for_test(4, one, "lost acknowledgement")
            .unwrap();
        assert_eq!(actor.snapshot().unwrap().revision, 5);
        actor.shutdown().unwrap();

        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        // The original revision cannot re-admit the command. No fresh retry.
        assert!(matches!(
            actor.append_user_message_local(4, one, "lost acknowledgement"),
            Err(StoreError::RevisionConflict)
        ));
        let page = actor
            .read_transcript(transcript_read(one, 5, 0, 10))
            .unwrap();
        assert_eq!(page.entries.len(), 3);
        assert_eq!(page.entries[0].id, "3");
        assert_eq!(page.entries[1].id, "4");
        assert_eq!(page.entries[1].reply_to.as_deref(), Some("3"));
        assert_eq!(page.entries[2].id, "5");
        assert_eq!(page.entries[2].text, "lost acknowledgement");
        assert!(
            actor
                .read_transcript(transcript_read(two, 5, 0, 10))
                .unwrap()
                .entries
                .is_empty()
        );
        // A genuinely new user action can proceed, but shares the exact
        // global allocator with the existing team queue.
        assert_eq!(actor.queue_local(wid(2), epoch(1), 5).unwrap().revision, 6);
        let new = actor
            .append_user_message_local(6, two, "distinct new input")
            .unwrap();
        assert_eq!(new.request_id.get(), 7);
        assert_eq!(new.revision, 7);
        assert_eq!(new.intent, None);
        actor.shutdown().unwrap();
        let s = scratch.store();
        assert_eq!(s.head.entries, 7);
        assert_eq!(s.head.revision, 7);
    }

    #[test]
    fn transcript_payload_tampering_refuses_reopen() {
        let scratch = Scratch::new();
        let mut s = scratch.store();
        create(&mut s, 1, "One");
        let scope = transcript_scope(1, 1);
        s.execute(
            Some(rid(100)),
            1,
            |_| {
                Ok(Record::Transcript(
                    transcript::TranscriptWrite::new(scope, None, "original").unwrap(),
                ))
            },
            true,
        )
        .unwrap();
        let changed = encode_record(&Record::Transcript(
            transcript::TranscriptWrite::new(scope, None, "changed").unwrap(),
        ));
        s.conn
            .execute(
                "UPDATE request_journal SET payload=?1 WHERE seq=2",
                [changed],
            )
            .unwrap();
        drop(s);
        assert!(matches!(
            CatalogStore::open(scratch.profile()),
            Err(StoreError::CorruptState)
        ));
    }

    #[test]
    fn transcript_process_exit_before_and_after_commit_reconciles_without_effect() {
        let scratch = Scratch::new();
        let mut s = scratch.store();
        create(&mut s, 1, "One");
        drop(s);
        crash(&scratch, "transcript-before", 74);
        let s = scratch.store();
        assert_eq!(s.head.revision, 1);
        assert!(s.state.desks[&wid(1)].transcript.is_empty());
        drop(s);
        crash(&scratch, "transcript-after", 73);
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let scope = transcript_scope(1, 1);
        let page = actor
            .read_transcript(transcript_read(scope, 2, 0, 1))
            .unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].id, "90");
        assert_eq!(page.entries[0].text, "fixed synthetic crash text");
        let receipt = actor
            .append_user_message(rid(90), 1, scope, "fixed synthetic crash text")
            .unwrap();
        assert_eq!(receipt.disposition, Disposition::AlreadyCommitted);
        assert_eq!(receipt.intent, None);
        assert_eq!(
            actor
                .read_transcript(transcript_read(scope, 2, 0, 1))
                .unwrap(),
            page
        );
        actor.shutdown().unwrap();
    }

    #[test]
    fn body_storage_explicit_migration_keeps_inline_bytes_and_reads_full_reply() {
        let scratch = Scratch::new();
        let scope = transcript_scope(1, 1);
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 1)
            .unwrap();
        let inline = actor
            .append_user_message_local(1, scope, "legacy inline")
            .unwrap();
        let long_user = "😀".repeat(MAX_USER_BODY_BYTES / 4);
        assert!(matches!(
            actor.append_user_message_body_local(2, scope, &long_user),
            Err(StoreError::MigrationRequired)
        ));
        assert_eq!(actor.snapshot().unwrap().revision, 2);
        actor.shutdown().unwrap();
        let s = scratch.store();
        assert_eq!(schema_version(&s.conn).unwrap(), VERSION);
        let old_head = s.head;
        let old_row: (Vec<u8>, Vec<u8>) = s
            .conn
            .query_row(
                "SELECT payload,digest FROM request_journal WHERE seq=2",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        drop(s);

        let actor =
            CatalogActor::open_with_body_storage(scratch.profile(), HostCapabilities::default())
                .unwrap();
        assert_eq!(actor.snapshot().unwrap().revision, 2);
        assert_eq!(
            actor
                .read_transcript(transcript_read(scope, 2, 0, 10))
                .unwrap()
                .entries[0]
                .id,
            inline.request_id.get().to_string()
        );
        assert!(matches!(
            actor.append_user_message_body_local(2, scope, &(long_user.clone() + "a")),
            Err(StoreError::Bound)
        ));
        let user = actor
            .append_user_message_body_local(2, scope, &long_user)
            .unwrap();
        assert_eq!(user.revision, 3);
        assert_eq!(user.intent, None);
        let long_reply = "好🙂".repeat(37_449); // 262143 bytes, no splitting
        assert_eq!(long_reply.len(), MAX_REPLY_BODY_BYTES - 1);
        assert!(matches!(
            actor.record_confirmed_reply_body_local(
                3,
                scope,
                user.request_id,
                &(long_reply.clone() + "ab")
            ),
            Err(StoreError::Bound)
        ));
        let reply = actor
            .record_confirmed_reply_body_local(3, scope, user.request_id, &long_reply)
            .unwrap();
        assert_eq!(reply.revision, 4);
        assert_eq!(reply.intent, None);
        let page = actor
            .read_transcript(transcript_read(scope, 4, 0, 10))
            .unwrap();
        assert_eq!(page.entries.len(), 3);
        assert_eq!(page.entries[1].text, long_user);
        assert_eq!(page.entries[2].text, long_reply);
        assert_eq!(
            page.entries[2].reply_to.as_deref(),
            Some(user.request_id.get().to_string().as_str())
        );
        actor.shutdown().unwrap();

        // Ordinary open can read the already explicitly upgraded catalog,
        // but never migrates a user's v2 database on its own.
        let s = scratch.store();
        assert_eq!(schema_version(&s.conn).unwrap(), BODY_VERSION);
        let row: (Vec<u8>, Vec<u8>) = s
            .conn
            .query_row(
                "SELECT payload,digest FROM request_journal WHERE seq=2",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, old_row);
        assert_eq!(old_head.revision, 2);
        assert_eq!(s.head.revision, 4);
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            2
        );
        assert_eq!(
            s.conn
                .query_row(
                    "SELECT length(payload) FROM request_journal WHERE seq=3",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            65
        );
        drop(s);
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert_eq!(
            actor
                .read_transcript(transcript_read(scope, 4, 0, 10))
                .unwrap(),
            page
        );
        actor.shutdown().unwrap();
    }

    #[test]
    fn body_page_budget_and_exact_duplicate_readback() {
        let scratch = Scratch::new();
        let mut s = CatalogStore::open_mode(scratch.profile(), true).unwrap();
        create(&mut s, 1, "Desk");
        let scope = transcript_scope(1, 1);
        let body = "x".repeat(MAX_REPLY_BODY_BYTES);
        for i in 0..5u64 {
            let rev = s.head.revision;
            let input = rid(100 + i * 2);
            let answer = rid(101 + i * 2);
            s.execute(
                Some(input),
                rev,
                |_| {
                    Ok(Record::Transcript(
                        transcript::TranscriptWrite::new_body(scope, None, "question").unwrap(),
                    ))
                },
                true,
            )
            .unwrap();
            let write = transcript::TranscriptWrite::new_body(scope, Some(input), &body).unwrap();
            let receipt = s
                .execute(
                    Some(answer),
                    rev + 1,
                    |_| Ok(Record::Transcript(write.clone())),
                    true,
                )
                .unwrap();
            let duplicate = s
                .execute(
                    Some(answer),
                    rev + 1,
                    |_| Ok(Record::Transcript(write)),
                    true,
                )
                .unwrap();
            assert_eq!(duplicate.disposition, Disposition::AlreadyCommitted);
            assert_eq!(duplicate.revision, receipt.revision);
            assert_eq!(duplicate.intent, None);
        }
        let rev = s.head.revision;
        let first = transcript::page(&s.state, transcript_read(scope, rev, 0, 100)).unwrap();
        let bytes = first.entries.iter().map(|e| e.text.len()).sum::<usize>();
        assert!(bytes <= MAX_TRANSCRIPT_PAGE_TEXT_BYTES);
        let cursor = first.next_after_revision.unwrap();
        let second = transcript::page(&s.state, transcript_read(scope, rev, cursor, 100)).unwrap();
        assert_eq!(second.next_after_revision, None);
        assert_eq!(first.entries.len() + second.entries.len(), 10);
        assert_eq!(s.head.entries, 11);
        drop(s);
        let s = scratch.store();
        assert_eq!(
            transcript::page(&s.state, transcript_read(scope, rev, 0, 100)).unwrap(),
            first
        );
    }

    #[test]
    fn corrupt_v2_refuses_explicit_body_migration_without_schema_change() {
        let scratch = Scratch::new();
        let mut s = scratch.store();
        create(&mut s, 1, "Legacy");
        let changed = encode_record(&Record::Create {
            workspace: wid(1),
            epoch: epoch(1),
            capacity: 2,
            title: "Corrupted legacy".into(),
        });
        let digest: Vec<u8> = s
            .conn
            .query_row("SELECT digest FROM request_journal WHERE seq=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        s.conn
            .execute(
                "UPDATE request_journal SET payload=?1 WHERE seq=1",
                [&changed],
            )
            .unwrap();
        drop(s);
        assert!(matches!(
            CatalogStore::open_mode(scratch.profile(), true),
            Err(StoreError::CorruptState)
        ));
        // The fixed test profile is still in our custody. Read raw bytes to
        // prove the failed upgrade did not change schema, corrupt row or hash.
        let profile = scratch.profile();
        let conn = Connection::open_with_flags(
            profile.root().join(DB),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .unwrap();
        assert_eq!(schema_version(&conn).unwrap(), VERSION);
        verify_schema(&conn, VERSION).unwrap();
        let row: (Vec<u8>, Vec<u8>) = conn
            .query_row(
                "SELECT payload,digest FROM request_journal WHERE seq=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, (changed, digest));
    }

    #[test]
    fn existing_body_duplicate_requires_exact_body_readback_or_poison() {
        let scratch = Scratch::new();
        let mut s = CatalogStore::open_mode(scratch.profile(), true).unwrap();
        create(&mut s, 1, "Desk");
        let scope = transcript_scope(1, 1);
        let write = transcript::TranscriptWrite::new_body(scope, None, "first").unwrap();
        s.execute(
            Some(rid(100)),
            1,
            |_| Ok(Record::Transcript(write.clone())),
            true,
        )
        .unwrap();
        s.conn
            .execute(
                "UPDATE transcript_body SET body=?1 WHERE request_id='100'",
                [&b"other"[..]],
            )
            .unwrap();
        let head = s.head;
        assert!(matches!(
            s.execute(Some(rid(100)), 1, |_| Ok(Record::Transcript(write)), true),
            Err(StoreError::CorruptState)
        ));
        assert_eq!(s.head, head);
        assert!(matches!(s.available(), Err(StoreError::Unavailable)));
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM request_journal", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            2
        );
        drop(s);
        assert!(matches!(
            CatalogStore::open(scratch.profile()),
            Err(StoreError::CorruptState)
        ));
    }

    #[test]
    fn body_hash_and_exact_row_bijection_refuse_corruption() {
        for tamper in ["hash", "missing", "extra"] {
            let scratch = Scratch::new();
            let mut s = CatalogStore::open_mode(scratch.profile(), true).unwrap();
            create(&mut s, 1, "Desk");
            let scope = transcript_scope(1, 1);
            s.execute(
                Some(rid(100)),
                1,
                |_| {
                    Ok(Record::Transcript(
                        transcript::TranscriptWrite::new_body(scope, None, "valid").unwrap(),
                    ))
                },
                true,
            )
            .unwrap();
            match tamper {
                "hash" => {
                    s.conn
                        .execute(
                            "UPDATE transcript_body SET body=?1 WHERE request_id='100'",
                            [&b"other"[..]],
                        )
                        .unwrap();
                }
                "missing" => {
                    s.conn
                        .execute("DELETE FROM transcript_body WHERE request_id='100'", [])
                        .unwrap();
                }
                "extra" => {
                    s.conn
                        .execute(
                            "INSERT INTO transcript_body VALUES('1',?1)",
                            [&b"not a message"[..]],
                        )
                        .unwrap();
                }
                _ => unreachable!(),
            }
            drop(s);
            assert!(matches!(
                CatalogStore::open(scratch.profile()),
                Err(StoreError::CorruptState)
            ));
        }
    }

    #[test]
    fn failed_body_commit_rolls_back_both_rows_and_poison_latches() {
        let scratch = Scratch::new();
        let mut s = CatalogStore::open_mode(scratch.profile(), true).unwrap();
        create(&mut s, 1, "Desk");
        s.conn.execute_batch("CREATE TRIGGER fixture_body_commit_failure BEFORE UPDATE ON catalog_meta BEGIN SELECT RAISE(ABORT,'fixed fixture'); END;").unwrap();
        let scope = transcript_scope(1, 1);
        assert!(matches!(
            s.execute(
                None,
                1,
                |_| Ok(Record::Transcript(
                    transcript::TranscriptWrite::new_body(scope, None, "never confirmed").unwrap()
                )),
                true
            ),
            Err(StoreError::Sql(_))
        ));
        assert!(matches!(s.available(), Err(StoreError::Unavailable)));
        assert_eq!(s.state.revision, 1);
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM request_journal", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        s.conn
            .execute_batch("DROP TRIGGER fixture_body_commit_failure")
            .unwrap();
        drop(s);
        let s = scratch.store();
        assert_eq!(s.head.revision, 1);
        assert!(s.state.desks[&wid(1)].transcript.is_empty());
    }

    #[test]
    fn migration_and_body_process_exit_boundaries_preserve_exact_catalog() {
        let scratch = Scratch::new();
        let mut s = scratch.store();
        create(&mut s, 1, "Desk");
        let before = s.head;
        drop(s);
        crash(&scratch, "migration-before", 76);
        let s = scratch.store();
        assert_eq!(schema_version(&s.conn).unwrap(), VERSION);
        assert_eq!(s.head, before);
        drop(s);
        crash(&scratch, "migration-after", 75);
        let s = scratch.store();
        assert_eq!(schema_version(&s.conn).unwrap(), BODY_VERSION);
        assert_eq!(s.head, before);
        drop(s);
        crash(&scratch, "body-before", 78);
        let s = scratch.store();
        assert_eq!(s.head, before);
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        drop(s);
        crash(&scratch, "body-after", 77);
        let mut s = scratch.store();
        assert_eq!(s.head.revision, 2);
        let scope = transcript_scope(1, 1);
        let text = "固定🙂".repeat(500);
        let page = transcript::page(&s.state, transcript_read(scope, 2, 0, 10)).unwrap();
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].text, text);
        let receipt = s
            .execute(
                Some(rid(90)),
                1,
                |_| {
                    Ok(Record::Transcript(
                        transcript::TranscriptWrite::new_body(scope, None, &text).unwrap(),
                    ))
                },
                true,
            )
            .unwrap();
        assert_eq!(receipt.disposition, Disposition::AlreadyCommitted);
        assert_eq!(receipt.intent, None);
        assert_eq!(s.head.entries, 2);
    }

    fn runtime_caps() -> HostCapabilities {
        HostCapabilities {
            runtime: true,
            teams: true,
        }
    }
    fn model_selection(context: ModelContext) -> ModelSelection {
        ModelSelection {
            profile_id: 17,
            profile_revision: 3,
            model: "fixture-model".into(),
            context_sha256: context.sha256,
        }
    }

    #[test]
    fn model_admission_exact_context_and_atomic_long_confirmed_reply() {
        let scratch = Scratch::new();
        let scope = transcript_scope(1, 1);
        let actor =
            CatalogActor::open_with_body_storage(scratch.profile(), HostCapabilities::default())
                .unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 2)
            .unwrap();
        let user = actor
            .append_user_message_local(1, scope, "user confirmed text")
            .unwrap()
            .request_id;
        let choice = model_selection(actor.read_model_context(scope, user, 2).unwrap());
        assert!(matches!(
            actor.admit_model_run(2, scope, user, choice.clone()),
            Err(StoreError::CapabilitiesDisabled)
        ));
        actor.shutdown().unwrap();
        let actor = CatalogActor::open(scratch.profile(), runtime_caps()).unwrap();
        let mut wrong = choice.clone();
        wrong.context_sha256[0] ^= 1;
        assert!(matches!(
            actor.admit_model_run(2, scope, user, wrong),
            Err(StoreError::RequestConflict)
        ));
        assert!(matches!(
            actor.admit_model_run(1, scope, user, choice.clone()),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.admit_model_run(2, transcript_scope(1, 2), user, choice.clone()),
            Err(StoreError::Core(CoreError::ScopeMismatch))
        ));
        assert_eq!(actor.read_model_for_user(scope, user, 2).unwrap(), None);
        let admission = actor
            .admit_model_run(2, scope, user, choice.clone())
            .unwrap();
        let Some(Intent::Launch { key, fence }) = admission.intent else {
            panic!("missing fresh data intent")
        };
        assert_eq!(admission.revision, 3);
        assert_eq!(actor.snapshot().unwrap().runs.len(), 1);
        let status = actor.read_model_for_user(scope, user, 3).unwrap().unwrap();
        assert_eq!(status.binding.selection, choice);
        assert_eq!(status.binding.authorized_revision, 2);
        assert_eq!(status.run.phase, RunPhase::DispatchUncertain);
        assert!(matches!(
            actor.admit_model_run(3, scope, user, choice.clone()),
            Err(StoreError::RequestConflict)
        ));
        assert!(matches!(
            actor.record_confirmed_reply_body_local(3, scope, user, "generic bypass"),
            Err(StoreError::Core(CoreError::InvalidPhase))
        ));
        let mut wrong = choice.clone();
        wrong.profile_revision += 1;
        assert!(matches!(
            actor.record_confirmed_model_reply(3, key, fence, user, &wrong, "wrong profile"),
            Err(StoreError::RequestConflict)
        ));
        assert!(matches!(
            actor.record_confirmed_model_reply(
                3,
                key,
                pixh_core::DispatchFence::from_persisted(fence.get() + 1).unwrap(),
                user,
                &choice,
                "wrong fence"
            ),
            Err(StoreError::Core(CoreError::WrongFence))
        ));
        assert!(matches!(
            actor.record_confirmed_model_reply(3, key, fence, rid(999), &choice, "wrong user"),
            Err(StoreError::InvalidInput)
        ));
        let full = "确认🙂".repeat(5000);
        let result = actor
            .record_confirmed_model_reply(3, key, fence, user, &choice, &full)
            .unwrap();
        assert_eq!(result.revision, 4);
        assert_eq!(result.intent, None);
        let status = actor.read_model_for_user(scope, user, 4).unwrap().unwrap();
        assert_eq!(status.run.phase, RunPhase::Closed);
        assert_eq!(status.run.result_id.unwrap().get(), result.request_id.get());
        let page = actor
            .read_transcript(transcript_read(scope, 4, 0, 10))
            .unwrap();
        assert_eq!(page.entries.len(), 2);
        assert_eq!(page.entries[1].text, full);
        assert_eq!(page.entries[1].id, result.request_id.get().to_string());
        actor.shutdown().unwrap();

        let actor = CatalogActor::open(scratch.profile(), runtime_caps()).unwrap();
        assert_eq!(
            actor.read_model_for_user(scope, user, 4).unwrap().unwrap(),
            status
        );
        assert_eq!(
            actor
                .read_transcript(transcript_read(scope, 4, 0, 10))
                .unwrap(),
            page
        );
        assert!(matches!(
            actor.record_confirmed_model_reply(3, key, fence, user, &choice, &full),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.record_confirmed_model_reply(4, key, fence, user, &choice, &full),
            Err(StoreError::Core(CoreError::InvalidPhase))
        ));
        actor.shutdown().unwrap();
        let s = scratch.store();
        assert_eq!(s.head.entries, 4);
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn model_admission_requires_explicit_body_schema_and_preserves_old_v2() {
        let scratch = Scratch::new();
        let scope = transcript_scope(1, 1);
        let actor = CatalogActor::open(scratch.profile(), runtime_caps()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 1)
            .unwrap();
        let user = actor
            .append_user_message_local(1, scope, "legacy input")
            .unwrap()
            .request_id;
        let choice = model_selection(actor.read_model_context(scope, user, 2).unwrap());
        assert!(matches!(
            actor.admit_model_run(2, scope, user, choice),
            Err(StoreError::MigrationRequired)
        ));
        assert_eq!(actor.snapshot().unwrap().revision, 2);
        assert!(actor.snapshot().unwrap().runs.is_empty());
        actor.shutdown().unwrap();
        let s = scratch.store();
        assert_eq!(schema_version(&s.conn).unwrap(), VERSION);
    }

    #[test]
    fn model_cancel_latches_and_generic_fact_cannot_bypass_fence() {
        let scratch = Scratch::new();
        let mut s = CatalogStore::open_mode(scratch.profile(), true).unwrap();
        create(&mut s, 1, "Desk");
        let scope = transcript_scope(1, 1);
        let user = s
            .execute(
                None,
                1,
                |_| {
                    Ok(Record::Transcript(
                        transcript::TranscriptWrite::new(scope, None, "hello").unwrap(),
                    ))
                },
                true,
            )
            .unwrap()
            .request_id;
        let choice = model_selection(model::context(&s.state, scope, user, 2).unwrap());
        let admitted = s
            .execute(
                None,
                2,
                |c| model::local_admission(c, scope, user, choice.clone()),
                false,
            )
            .unwrap();
        let Some(Intent::Launch { key, fence }) = admitted.intent else {
            panic!("missing launch")
        };
        assert!(matches!(
            s.execute(
                None,
                3,
                |c| c.core_record(Command::ConfirmExit { key, fence }),
                false
            ),
            Err(StoreError::Core(CoreError::InvalidPhase))
        ));
        assert!(matches!(
            s.execute(None, 3, |c| c.core_record(Command::ArmDispatch(key)), false),
            Err(StoreError::Core(CoreError::InvalidPhase))
        ));
        let cancel = s
            .execute(None, 3, |c| model::cancel(c, key), false)
            .unwrap();
        assert_eq!(cancel.intent, None);
        let read = model::readback_for_user(&s.state, scope, user, 4)
            .unwrap()
            .unwrap();
        assert!(read.run.cancel_requested);
        assert_eq!(read.run.phase, RunPhase::DispatchUncertain);
        let write = transcript::TranscriptWrite::new_body(scope, Some(user), "late text").unwrap();
        let completion = model::Completion {
            key,
            fence,
            selection_sha256: choice.digest(),
            write,
        };
        assert!(matches!(
            s.execute(None, 4, |_| Ok(Record::ModelComplete(completion)), true),
            Err(StoreError::Core(CoreError::InvalidPhase))
        ));
        assert_eq!(s.head.entries, 4);
        drop(s);
        let s = scratch.store();
        assert_eq!(
            model::readback_for_user(&s.state, scope, user, 4)
                .unwrap()
                .unwrap(),
            read
        );
        assert_eq!(s.state.desks[&wid(1)].transcript.len(), 1);
    }

    #[test]
    fn exact_model_non_success_closure_keeps_remote_truth_and_frees_local_slot() {
        for reason in [
            ModelEndReason::NotAttempted,
            ModelEndReason::RemoteOutcomeUnknown,
        ] {
            let scratch = Scratch::new();
            let scope = transcript_scope(1, 1);
            let actor =
                CatalogActor::open_with_body_storage(scratch.profile(), runtime_caps()).unwrap();
            actor
                .create_workspace(0, wid(1), epoch(1), "Desk", 1)
                .unwrap();
            let user = actor
                .append_user_message_local(1, scope, "question")
                .unwrap()
                .request_id;
            let selection = model_selection(actor.read_model_context(scope, user, 2).unwrap());
            let admission = actor
                .admit_model_run(2, scope, user, selection.clone())
                .unwrap();
            let Some(Intent::Launch { key, fence }) = admission.intent else {
                panic!("fresh admission")
            };
            let mut wrong = selection.clone();
            wrong.profile_revision += 1;
            assert!(matches!(
                actor.record_model_end(3, key, fence, user, &wrong, reason),
                Err(StoreError::RequestConflict)
            ));
            assert!(matches!(
                actor.record_model_end(
                    3,
                    key,
                    pixh_core::DispatchFence::from_persisted(fence.get() + 1).unwrap(),
                    user,
                    &selection,
                    reason
                ),
                Err(StoreError::Core(CoreError::WrongFence))
            ));
            let expected = if reason == ModelEndReason::NotAttempted {
                actor.cancel_model_admission(3, key).unwrap().revision
            } else {
                3
            };
            let ended = actor
                .record_model_end(expected, key, fence, user, &selection, reason)
                .unwrap();
            assert_eq!(ended.intent, None);
            assert_eq!(ended.revision, expected + 1);
            let status = actor
                .read_model_for_user(scope, user, ended.revision)
                .unwrap()
                .unwrap();
            assert_eq!(status.termination, Some(reason));
            assert_eq!(status.run.phase, RunPhase::Closed);
            assert!(status.run.result_id.is_none());
            assert_eq!(
                status.run.closed_by,
                Some(match reason {
                    ModelEndReason::NotAttempted => pixh_core::ClosedBy::ConfirmedNoEffect,
                    ModelEndReason::RemoteOutcomeUnknown => pixh_core::ClosedBy::ConfirmedExit,
                })
            );
            assert!(matches!(
                actor.record_model_end(ended.revision, key, fence, user, &selection, reason),
                Err(StoreError::Core(CoreError::InvalidPhase))
            ));
            assert!(matches!(
                actor.admit_model_run(ended.revision, scope, user, selection.clone()),
                Err(StoreError::RequestConflict)
            ));
            assert!(matches!(
                actor.record_confirmed_model_reply(
                    ended.revision,
                    key,
                    fence,
                    user,
                    &selection,
                    "late body"
                ),
                Err(StoreError::Core(CoreError::InvalidPhase))
            ));
            assert_eq!(
                actor
                    .read_transcript(transcript_read(scope, ended.revision, 0, 10))
                    .unwrap()
                    .entries
                    .len(),
                1
            );
            let next = actor
                .append_user_message_local(ended.revision, scope, "new deliberate question")
                .unwrap();
            let selection2 = model_selection(
                actor
                    .read_model_context(scope, next.request_id, next.revision)
                    .unwrap(),
            );
            let next_admission = actor
                .admit_model_run(next.revision, scope, next.request_id, selection2)
                .unwrap();
            assert!(matches!(next_admission.intent, Some(Intent::Launch { .. })));
            actor.shutdown().unwrap();
            let actor = CatalogActor::open(scratch.profile(), runtime_caps()).unwrap();
            let replay = actor
                .read_model_for_user(scope, user, next_admission.revision)
                .unwrap()
                .unwrap();
            assert_eq!(replay.termination, Some(reason));
            assert_eq!(replay.run, status.run);
            assert_eq!(replay.binding, status.binding);
            assert_eq!(
                actor
                    .read_model_for_user(scope, next.request_id, next_admission.revision)
                    .unwrap()
                    .unwrap()
                    .run
                    .phase,
                RunPhase::DispatchUncertain
            );
            actor.shutdown().unwrap();
        }
    }

    #[cfg(feature = "provider-profile-metadata")]
    #[test]
    fn prior_model_recovery_after_actual_process_exit_exact_old_binding() {
        let scratch = Scratch::new();
        let mut s = CatalogStore::open_mode(scratch.profile(), true).unwrap();
        create(&mut s, 1, "Desk");
        let scope = transcript_scope(1, 1);
        let user = s
            .execute(
                None,
                1,
                |_| {
                    Ok(Record::Transcript(
                        transcript::TranscriptWrite::new(scope, None, "fixed model question")
                            .unwrap(),
                    ))
                },
                true,
            )
            .unwrap()
            .request_id;
        drop(s);
        // Real child exits immediately after durable model admission. Even
        // this fixture cannot authorize a NotAttempted claim on restart.
        crash(&scratch, "model-admit-after", 79);
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert!(matches!(
            actor.prior_model_recovery_candidates(scope, 3),
            Err(StoreError::InvalidInput)
        )); // unselected scope
        let revision = actor.select_workspace(3, Some(wid(1))).unwrap();
        assert_eq!(revision, 4);
        let candidates = actor
            .prior_model_recovery_candidates(scope, revision)
            .unwrap();
        assert_eq!(candidates.len(), 1);
        let candidate = &candidates[0];
        assert_eq!(candidate.user_message, user);
        assert_eq!(candidate.revision, revision);
        assert_eq!(candidate.profile_id, 17);
        assert_eq!(candidate.profile_revision, 3);
        let key = candidate.key;
        let known = actor
            .read_model_for_user(scope, user, revision)
            .unwrap()
            .unwrap();
        assert_eq!(known.run.phase, RunPhase::DispatchUncertain);
        assert!(matches!(
            actor.enable_model_runtime(revision),
            Err(StoreError::Unavailable)
        ));
        assert!(matches!(
            actor.record_model_end(
                revision,
                key,
                known.run.fence.unwrap(),
                user,
                &known.binding.selection,
                ModelEndReason::NotAttempted
            ),
            Err(StoreError::CapabilitiesDisabled)
        ));
        // The original user is no longer the tail; recover the captured
        // binding, not a guessed most-recent message.
        let later = actor
            .append_user_message_body_local(revision, scope, "later local note")
            .unwrap();
        assert!(matches!(
            actor.reconcile_prior_model(scope, revision, key.run, user),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.prior_model_recovery_candidates(transcript_scope(1, 2), later.revision),
            Err(StoreError::Core(CoreError::ScopeMismatch))
        ));
        assert!(matches!(
            actor.reconcile_prior_model(scope, later.revision, key.run, later.request_id),
            Err(StoreError::RequestConflict)
        ));
        assert!(matches!(
            actor.reconcile_prior_model(
                scope,
                later.revision,
                RunId::new(key.run.get() + 1).unwrap(),
                user
            ),
            Err(StoreError::InvalidInput)
        ));
        let candidates = actor
            .prior_model_recovery_candidates(scope, later.revision)
            .unwrap();
        assert_eq!(candidates[0].user_message, user);
        assert_eq!(candidates[0].revision, later.revision);
        let before = actor
            .read_transcript(transcript_read(scope, later.revision, 0, 10))
            .unwrap();
        let closed = actor
            .reconcile_prior_model(scope, later.revision, key.run, user)
            .unwrap();
        assert_eq!(closed.disposition, Disposition::Committed);
        assert_eq!(closed.intent, None);
        assert_eq!(closed.revision, later.revision + 1);
        let read = actor
            .read_model_for_user(scope, user, closed.revision)
            .unwrap()
            .unwrap();
        assert_eq!(read.binding, known.binding);
        assert_eq!(read.run.phase, RunPhase::Closed);
        assert_eq!(read.run.closed_by, Some(pixh_core::ClosedBy::ConfirmedExit));
        assert!(read.run.result_id.is_none());
        assert_eq!(read.termination, Some(ModelEndReason::RemoteOutcomeUnknown));
        assert_eq!(
            actor
                .read_transcript(transcript_read(scope, closed.revision, 0, 10))
                .unwrap()
                .entries,
            before.entries
        );
        assert!(
            actor
                .prior_model_recovery_candidates(scope, closed.revision)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            actor.reconcile_prior_model(scope, closed.revision, key.run, user),
            Err(StoreError::InvalidInput)
        ));
        assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
        actor.shutdown().unwrap();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let readback = actor
            .read_model_for_user(scope, user, closed.revision)
            .unwrap()
            .unwrap();
        assert_eq!(readback, read);
        assert!(
            actor
                .prior_model_recovery_candidates(scope, closed.revision)
                .unwrap()
                .is_empty()
        );
        assert!(
            actor
                .enable_model_runtime(closed.revision)
                .unwrap()
                .runtime_enabled
        );
        assert!(matches!(
            actor.prior_model_recovery_candidates(scope, closed.revision),
            Err(StoreError::CapabilitiesDisabled)
        ));
        // The prior profile identity isn't reallocated after recovery.
        let metadata = ApprovedProviderMetadata::confirmed_by_host(
            "https://example.org/v1/chat/completions",
            "fixture-model",
            ProfileMode::Anonymous,
        )
        .unwrap();
        let configured = actor.create_provider_profile(0, metadata).unwrap();
        assert!(configured.version.id > known.binding.selection.profile_id);
        actor.shutdown().unwrap();
    }

    #[cfg(feature = "provider-profile-metadata")]
    #[test]
    fn prior_recovery_refused_for_current_session_and_same_user_never_replayed() {
        let scratch = Scratch::new();
        let actor =
            CatalogActor::open_with_body_storage(scratch.profile(), runtime_caps()).unwrap();
        let scope = transcript_scope(1, 1);
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 1)
            .unwrap();
        let rev = actor.select_workspace(1, Some(wid(1))).unwrap();
        let user = actor
            .append_user_message_body_local(rev, scope, "synthetic question")
            .unwrap();
        let selection = model_selection(
            actor
                .read_model_context(scope, user.request_id, user.revision)
                .unwrap(),
        );
        let admitted = actor
            .admit_model_run(user.revision, scope, user.request_id, selection.clone())
            .unwrap();
        let Some(Intent::Launch { key, .. }) = admitted.intent else {
            panic!("missing admission")
        };
        assert!(matches!(
            actor.prior_model_recovery_candidates(scope, admitted.revision),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(matches!(
            actor.reconcile_prior_model(scope, admitted.revision, key.run, user.request_id),
            Err(StoreError::CapabilitiesDisabled)
        ));
        actor.shutdown().unwrap();
        // New ordinary lease, not a current-session worker.
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert_eq!(
            actor
                .prior_model_recovery_candidates(scope, admitted.revision)
                .unwrap()[0]
                .key,
            key
        );
        let closed = actor
            .reconcile_prior_model(scope, admitted.revision, key.run, user.request_id)
            .unwrap();
        assert!(
            actor
                .enable_model_runtime(closed.revision)
                .unwrap()
                .runtime_enabled
        );
        let selection = model_selection(
            actor
                .read_model_context(scope, user.request_id, closed.revision)
                .unwrap(),
        );
        assert!(matches!(
            actor.admit_model_run(closed.revision, scope, user.request_id, selection),
            Err(StoreError::RequestConflict)
        ));
        let next = actor
            .append_user_message_body_local(closed.revision, scope, "new deliberate question")
            .unwrap();
        let next_selection = model_selection(
            actor
                .read_model_context(scope, next.request_id, next.revision)
                .unwrap(),
        );
        let next_admission = actor
            .admit_model_run(next.revision, scope, next.request_id, next_selection)
            .unwrap();
        assert!(matches!(next_admission.intent, Some(Intent::Launch { .. })));
        // After enable the recovery path remains unavailable even when a
        // new admission is unresolved in this current session.
        assert!(matches!(
            actor.prior_model_recovery_candidates(scope, next_admission.revision),
            Err(StoreError::CapabilitiesDisabled)
        ));
        actor.shutdown().unwrap();
    }

    #[test]
    fn model_process_exit_admission_and_settlement_replay_no_new_intent() {
        let scratch = Scratch::new();
        let mut s = CatalogStore::open_mode(scratch.profile(), true).unwrap();
        create(&mut s, 1, "Desk");
        let scope = transcript_scope(1, 1);
        let user = s
            .execute(
                None,
                1,
                |_| {
                    Ok(Record::Transcript(
                        transcript::TranscriptWrite::new(scope, None, "fixed model question")
                            .unwrap(),
                    ))
                },
                true,
            )
            .unwrap()
            .request_id;
        drop(s);

        crash(&scratch, "model-admit-before", 80);
        let s = scratch.store();
        assert_eq!(s.head.revision, 2);
        assert!(
            model::readback_for_user(&s.state, scope, user, 2)
                .unwrap()
                .is_none()
        );
        assert!(s.state.desks[&wid(1)].workspace.list().next().is_none());
        drop(s);
        crash(&scratch, "model-admit-after", 79);
        let mut s = scratch.store();
        let status = model::readback_for_user(&s.state, scope, user, 3)
            .unwrap()
            .unwrap();
        assert_eq!(status.run.phase, RunPhase::DispatchUncertain);
        assert!(matches!(
            s.execute(
                None,
                3,
                |c| model::local_admission(c, scope, user, status.binding.selection.clone()),
                false
            ),
            Err(StoreError::RequestConflict)
        ));
        drop(s);
        crash(&scratch, "model-result-before", 82);
        let s = scratch.store();
        assert_eq!(s.head.revision, 3);
        assert_eq!(
            model::readback_for_user(&s.state, scope, user, 3)
                .unwrap()
                .unwrap(),
            status
        );
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
        drop(s);
        crash(&scratch, "model-result-after", 81);
        let s = scratch.store();
        let read = model::readback_for_user(&s.state, scope, user, 4)
            .unwrap()
            .unwrap();
        assert_eq!(read.run.phase, RunPhase::Closed);
        assert_eq!(read.run.result_id.unwrap().get(), 91);
        let page = transcript::page(&s.state, transcript_read(scope, 4, 0, 10)).unwrap();
        assert_eq!(page.entries.len(), 2);
        assert_eq!(page.entries[1].id, "91");
        assert_eq!(page.entries[1].text, "固定回答🙂".repeat(500));
        assert_eq!(s.head.entries, 4);
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    #[ignore = "fixed child fixture only"]
    fn catalog_crash_child() {
        let root = PathBuf::from(std::env::var_os("PIXH_TEST_CATALOG_ROOT").unwrap());
        assert_eq!(
            root.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert!(
            root.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("pixh-catalog-fixture-"))
        );
        assert_eq!(root.canonicalize().unwrap(), root);
        let mut s = CatalogStore::open(HostProfile::open(&root).unwrap()).unwrap();
        let mode = std::env::var("PIXH_TEST_CATALOG_MODE").unwrap();
        if mode == "team-arm-before" || mode == "team-arm-after" {
            assert_eq!(schema_version(&s.conn).unwrap(), TEAM_QUEUE_VERSION);
            let record = Record::TeamArm(fixed_team_arm_record(&s.state));
            if mode.ends_with("-after") {
                let receipt = s.execute(Some(rid(91)), 6, |_| Ok(record), false).unwrap();
                assert!(matches!(receipt.intent, Some(Intent::Launch { .. })));
                // The synthetic process deliberately executes NOTHING.
                std::process::exit(98);
            }
            let tx = s
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let plan = plan_tx(
                &tx,
                &s.state,
                s.head,
                Some(rid(91)),
                6,
                |_| Ok(record),
                false,
            )
            .unwrap();
            assert!(matches!(plan, Plan::New(_)));
            std::process::exit(97);
        }
        if mode == "team-queue-before" || mode == "team-queue-after" {
            assert_eq!(schema_version(&s.conn).unwrap(), TEAM_QUEUE_VERSION);
            let record = fixed_team_queue_record(&s.state);
            if mode.ends_with("-after") {
                let receipt = s.execute(Some(rid(90)), 5, |_| Ok(record), true).unwrap();
                assert_eq!(receipt.intent, None);
                std::process::exit(96);
            }
            let tx = s
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let plan = plan_tx(
                &tx,
                &s.state,
                s.head,
                Some(rid(90)),
                5,
                |_| Ok(record),
                true,
            )
            .unwrap();
            assert!(matches!(plan, Plan::New(_)));
            std::process::exit(95);
        }
        if mode == "team-migration-before" || mode == "team-migration-after" {
            let tx = s
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            stage_team_migration(&tx).unwrap();
            if mode.ends_with("-after") {
                tx.commit().unwrap();
                std::process::exit(84)
            }
            std::process::exit(83);
        }
        if mode == "team-before" || mode == "team-after" {
            let scope = pixh_team::Scope {
                workspace: wid(1),
                epoch: epoch(1),
            };
            let record = team::local_record(
                &s.state,
                scope,
                TeamAction::CreateMember {
                    kind: pixh_team::MemberKind::Human,
                    name: "Synthetic".into(),
                    role_label: "Review".into(),
                },
            )
            .unwrap();
            if mode.ends_with("-after") {
                let r = s.execute(Some(rid(90)), 2, |_| Ok(record), true).unwrap();
                assert_eq!(r.intent, None);
                std::process::exit(86)
            }
            let tx = s
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let plan = plan_tx(
                &tx,
                &s.state,
                s.head,
                Some(rid(90)),
                2,
                |_| Ok(record),
                true,
            )
            .unwrap();
            assert!(matches!(plan, Plan::New(_)));
            std::process::exit(85)
        }
        if matches!(
            mode.as_str(),
            "team-start-before" | "team-start-after" | "team-cancel-before" | "team-cancel-after"
        ) {
            let scope = pixh_team::Scope {
                workspace: wid(1),
                epoch: epoch(1),
            };
            let task = pixh_team::TaskId::new(4).unwrap();
            let (command, id, expected, code) = if mode.starts_with("team-start-") {
                (
                    pixh_team::Command::StartHumanTask {
                        task,
                        expected_task_revision: 5,
                    },
                    rid(90),
                    7,
                    if mode.ends_with("-after") { 92 } else { 91 },
                )
            } else {
                (
                    pixh_team::Command::CancelHumanTask {
                        task,
                        expected_task_revision: 8,
                    },
                    rid(91),
                    8,
                    if mode.ends_with("-after") { 94 } else { 93 },
                )
            };
            let record = team::local_record(&s.state, scope, TeamAction::Change(command)).unwrap();
            if mode.ends_with("-after") {
                let receipt = s.execute(Some(id), expected, |_| Ok(record), true).unwrap();
                assert_eq!(receipt.intent, None);
                std::process::exit(code);
            }
            let tx = s
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let plan = plan_tx(
                &tx,
                &s.state,
                s.head,
                Some(id),
                expected,
                |_| Ok(record),
                true,
            )
            .unwrap();
            assert!(matches!(plan, Plan::New(_)));
            std::process::exit(code);
        }
        if matches!(
            mode.as_str(),
            "model-admit-before"
                | "model-admit-after"
                | "model-result-before"
                | "model-result-after"
        ) {
            let scope = transcript_scope(1, 1);
            let user = rid(2);
            let (record, id, expected, local_only, code) = if mode.starts_with("model-admit-") {
                let choice = model_selection(model::context(&s.state, scope, user, 2).unwrap());
                (
                    model::local_admission(&s.state, scope, user, choice).unwrap(),
                    rid(90),
                    2,
                    false,
                    if mode.ends_with("-after") { 79 } else { 80 },
                )
            } else {
                let status = model::readback_for_user(&s.state, scope, user, 3)
                    .unwrap()
                    .unwrap();
                let record = Record::ModelComplete(model::Completion {
                    key: status.binding.key,
                    fence: status.run.fence.unwrap(),
                    selection_sha256: status.binding.selection.digest(),
                    write: transcript::TranscriptWrite::new_body(
                        scope,
                        Some(user),
                        &"固定回答🙂".repeat(500),
                    )
                    .unwrap(),
                });
                (
                    record,
                    rid(91),
                    3,
                    true,
                    if mode.ends_with("-after") { 81 } else { 82 },
                )
            };
            if mode.ends_with("-after") {
                let receipt = s
                    .execute(Some(id), expected, |_| Ok(record), local_only)
                    .unwrap();
                assert_eq!(receipt.intent.is_some(), !local_only);
                std::process::exit(code);
            }
            s.conn.pragma_update(None, "cache_size", 1).unwrap();
            let tx = s
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let plan = plan_tx(
                &tx,
                &s.state,
                s.head,
                Some(id),
                expected,
                |_| Ok(record),
                local_only,
            )
            .unwrap();
            assert!(matches!(plan, Plan::New(_)));
            std::process::exit(code);
        }
        if mode == "migration-before" || mode == "migration-after" {
            s.conn.pragma_update(None, "cache_size", 1).unwrap();
            let tx = s
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            stage_body_migration(&tx).unwrap();
            if mode == "migration-after" {
                tx.commit().unwrap();
                std::process::exit(75);
            }
            std::process::exit(76);
        }
        if mode == "body-before" || mode == "body-after" {
            let record = Record::Transcript(
                transcript::TranscriptWrite::new_body(
                    transcript_scope(1, 1),
                    None,
                    &"固定🙂".repeat(500),
                )
                .unwrap(),
            );
            if mode == "body-after" {
                let receipt = s.execute(Some(rid(90)), 1, |_| Ok(record), true).unwrap();
                assert_eq!(receipt.intent, None);
                std::process::exit(77);
            }
            s.conn.pragma_update(None, "cache_size", 1).unwrap();
            let tx = s
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let plan = plan_tx(
                &tx,
                &s.state,
                s.head,
                Some(rid(90)),
                1,
                |_| Ok(record),
                true,
            )
            .unwrap();
            assert!(matches!(plan, Plan::New(_)));
            std::process::exit(78);
        }
        let k = key(1, 1, 1);
        if mode == "transcript-after" || mode == "transcript-before" {
            let record = Record::Transcript(
                transcript::TranscriptWrite::new(
                    transcript_scope(1, 1),
                    None,
                    "fixed synthetic crash text",
                )
                .unwrap(),
            );
            if mode == "transcript-after" {
                let receipt = s.execute(Some(rid(90)), 1, |_| Ok(record), true).unwrap();
                assert_eq!(receipt.intent, None);
                std::process::exit(73);
            }
            let tx = s
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let plan = plan_tx(
                &tx,
                &s.state,
                s.head,
                Some(rid(90)),
                1,
                |_| Ok(record),
                true,
            )
            .unwrap();
            assert!(matches!(plan, Plan::New(_)));
            std::process::exit(74);
        }
        if mode == "after" {
            let r = s
                .execute(
                    Some(rid(90)),
                    2,
                    |c| c.core_record(Command::ArmDispatch(k)),
                    false,
                )
                .unwrap();
            assert!(matches!(r.intent, Some(Intent::Launch { .. })));
            std::process::exit(71);
        } else if mode == "before" {
            s.conn.pragma_update(None, "cache_size", 1).unwrap();
            let tx = s
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let p = plan_tx(
                &tx,
                &s.state,
                s.head,
                Some(rid(90)),
                2,
                |c| c.core_record(Command::ArmDispatch(k)),
                false,
            )
            .unwrap();
            assert!(matches!(p, Plan::New(_)));
            std::process::exit(72);
        } else {
            panic!("bad fixed mode");
        }
    }
    fn crash(scratch: &Scratch, mode: &str, code: i32) {
        let mut command = ProcessCommand::new(std::env::current_exe().unwrap());
        command
            .args(["--ignored", "--exact", "tests::catalog_crash_child"])
            .env_clear()
            .env("PIXH_TEST_CATALOG_ROOT", &scratch.0)
            .env("PIXH_TEST_CATALOG_MODE", mode)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for key in ["SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR"] {
            if let Some(v) = std::env::var_os(key) {
                command.env(key, v);
            }
        }
        let mut child = command.spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert_eq!(status.code(), Some(code));
                return;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("fixture deadline");
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    #[test]
    fn process_exit_before_commit_rolls_back_and_after_commit_never_reemits() {
        let scratch = Scratch::new();
        let mut s = scratch.store();
        create(&mut s, 1, "Desk");
        let k = key(1, 1, 1);
        queue(&mut s, k);
        drop(s);
        crash(&scratch, "before", 72);
        let s = scratch.store();
        assert_eq!(s.head.revision, 2);
        assert_eq!(
            s.state.desks[&wid(1)].workspace.get(k).unwrap().phase,
            RunPhase::Queued
        );
        drop(s);
        crash(&scratch, "after", 71);
        let mut s = scratch.store();
        assert_eq!(s.head.revision, 3);
        let r = s
            .execute(
                Some(rid(90)),
                2,
                |_| {
                    Ok(Record::Core {
                        workspace_revision: 1,
                        command: Command::ArmDispatch(k),
                    })
                },
                false,
            )
            .unwrap();
        assert_eq!(r.disposition, Disposition::AlreadyCommitted);
        assert_eq!(r.intent, None);
        assert_eq!(
            s.state.desks[&wid(1)].workspace.get(k).unwrap().phase,
            RunPhase::DispatchUncertain
        );
    }
    #[test]
    fn ordinary_actor_explicit_team_admission_preserves_v2_v3_and_reopens_v4() {
        use pixh_team::{MemberKind, Scope};
        for original_version in [VERSION, BODY_VERSION] {
            let scratch = Scratch::new();
            let caps = HostCapabilities::default();
            let scope = Scope {
                workspace: wid(1),
                epoch: epoch(1),
            };
            let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
            actor
                .create_workspace(0, wid(1), epoch(1), "Desk", 6)
                .unwrap();
            actor.select_workspace(1, Some(wid(1))).unwrap();
            actor
                .append_user_message_local(2, transcript_scope(1, 1), "old inline")
                .unwrap();
            actor.shutdown().unwrap();
            if original_version == BODY_VERSION {
                let actor = CatalogActor::open_with_body_storage(scratch.profile(), caps).unwrap();
                actor
                    .append_user_message_body_local(3, transcript_scope(1, 1), &"界".repeat(1000))
                    .unwrap();
                actor.shutdown().unwrap();
            }
            let (old_state, old_head, old_bytes) = {
                let store = scratch.store();
                assert_eq!(schema_version(&store.conn).unwrap(), original_version);
                (
                    store.state.clone(),
                    store.head,
                    private_database_bytes(&scratch.0.join("profile-v1").join(DB)).unwrap(),
                )
            };
            let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
            let revision = actor.snapshot().unwrap().revision;
            let before = actor.team_catalog_setup_state().unwrap();
            assert_eq!(
                before,
                TeamCatalogSetupState {
                    revision,
                    body_storage: original_version == BODY_VERSION,
                    team_storage: false,
                    team_enabled: false,
                }
            );
            assert!(matches!(
                actor.enable_team_catalog(revision - 1),
                Err(StoreError::RevisionConflict)
            ));
            assert!(matches!(
                actor.read_team(scope, revision),
                Err(StoreError::CapabilitiesDisabled)
            ));
            let page_before = actor
                .read_transcript(transcript_read(transcript_scope(1, 1), revision, 0, 10))
                .unwrap();
            let enabled = actor.enable_team_catalog(revision).unwrap();
            assert_eq!(
                enabled,
                TeamCatalogSetupState {
                    revision,
                    body_storage: true,
                    team_storage: true,
                    team_enabled: true,
                }
            );
            assert!(!actor.snapshot().unwrap().capabilities.runtime);
            assert_eq!(
                actor
                    .read_transcript(transcript_read(transcript_scope(1, 1), revision, 0, 10))
                    .unwrap(),
                page_before
            );
            assert!(actor.read_team(scope, revision).unwrap().members.is_empty());
            assert!(HostProfile::open(&scratch.0).is_err());
            let backup = scratch
                .0
                .join("profile-v1")
                .join(if original_version == VERSION {
                    PRE_TEAM_V2_BACKUP
                } else {
                    PRE_TEAM_V3_BACKUP
                });
            assert_eq!(private_database_bytes(&backup).unwrap(), old_bytes);
            assert!(
                !scratch
                    .0
                    .join("profile-v1")
                    .join(PRE_RUNTIME_BACKUP)
                    .exists()
            );
            assert!(
                !scratch
                    .0
                    .join("profile-v1")
                    .join("provider-profiles-v1.sqlite3")
                    .exists()
            );
            actor.shutdown().unwrap();
            {
                let store = scratch.store();
                assert_eq!(schema_version(&store.conn).unwrap(), TEAM_VERSION);
                assert_eq!(store.state, old_state);
                assert_eq!(store.head, old_head);
            }
            let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
            let reopened = actor.team_catalog_setup_state().unwrap();
            assert!(reopened.team_storage && !reopened.team_enabled);
            assert!(matches!(
                actor.read_team(scope, revision),
                Err(StoreError::CapabilitiesDisabled)
            ));
            assert_eq!(actor.enable_team_catalog(revision).unwrap(), enabled);
            let added = actor
                .mutate_team(
                    scope,
                    revision,
                    TeamAction::CreateMember {
                        kind: MemberKind::Human,
                        name: "Human".into(),
                        role_label: "Reviewer".into(),
                    },
                )
                .unwrap();
            assert_eq!(added.receipt.revision, revision + 1);
            assert!(added.receipt.intent.is_none());
            actor.shutdown().unwrap();
            let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
            actor.enable_team_catalog(revision + 1).unwrap();
            assert_eq!(
                actor.read_team(scope, revision + 1).unwrap(),
                added.snapshot
            );
            actor.shutdown().unwrap();
            assert_eq!(private_database_bytes(&backup).unwrap(), old_bytes);
        }
    }

    #[test]
    fn ordinary_team_admission_refuses_nonclosed_runtime_and_foreign_backup() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 6)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        actor.queue_local(wid(1), epoch(1), 2).unwrap();
        assert!(matches!(
            actor.enable_team_catalog(3),
            Err(StoreError::Unavailable)
        ));
        assert!(!actor.team_catalog_setup_state().unwrap().team_storage);
        assert!(
            !scratch
                .0
                .join("profile-v1")
                .join(PRE_TEAM_V2_BACKUP)
                .exists()
        );
        actor.cancel_queued_local(key(1, 1, 1), 3).unwrap();
        actor.shutdown().unwrap();
        let actor = CatalogActor::open(
            scratch.profile(),
            HostCapabilities {
                runtime: true,
                teams: true,
            },
        )
        .unwrap();
        assert!(matches!(
            actor.enable_team_catalog(4),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(!actor.team_catalog_setup_state().unwrap().team_storage);
        actor.shutdown().unwrap();
        let backup = scratch.0.join("profile-v1").join(PRE_TEAM_V2_BACKUP);
        fs::write(&backup, b"foreign backup").unwrap();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let before = actor.snapshot().unwrap();
        assert!(matches!(
            actor.enable_team_catalog(4),
            Err(StoreError::UnsafeStore)
        ));
        // Unsafe custody poisons the current lease, even after rollback.
        assert!(matches!(
            actor.team_catalog_setup_state(),
            Err(StoreError::Unavailable)
        ));
        assert!(matches!(actor.snapshot(), Err(StoreError::Unavailable)));
        assert!(matches!(
            actor.enable_team_catalog(4),
            Err(StoreError::Unavailable)
        ));
        actor.shutdown().unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"foreign backup");
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert_eq!(actor.snapshot().unwrap(), before);
        assert_eq!(
            actor.team_catalog_setup_state().unwrap(),
            TeamCatalogSetupState {
                revision: 4,
                body_storage: false,
                team_storage: false,
                team_enabled: false,
            }
        );
        actor.shutdown().unwrap();
        let store = scratch.store();
        assert_eq!(schema_version(&store.conn).unwrap(), VERSION);
        assert_eq!(store.head.revision, 4);
    }

    #[cfg(feature = "provider-profile-metadata")]
    #[test]
    fn ordinary_same_actor_team_then_model_opt_in_and_idle_coexistence() {
        use pixh_team::{MemberKind, Scope, TaskKind};
        let scratch = Scratch::new();
        let caps = HostCapabilities::default();
        let team_scope = Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        let chat_scope = transcript_scope(1, 1);
        let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 2)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        let before = actor.team_catalog_setup_state().unwrap();
        assert!(!before.team_enabled && !before.team_storage && !before.body_storage);
        assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
        let team = actor.enable_team_catalog(2).unwrap();
        assert!(team.team_enabled && team.team_storage && team.body_storage);
        assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
        let created = actor
            .mutate_team(
                team_scope,
                2,
                TeamAction::CreateMember {
                    kind: MemberKind::Human,
                    name: "Reviewer".into(),
                    role_label: "Human".into(),
                },
            )
            .unwrap();
        assert_eq!(created.receipt.revision, 3);
        assert!(created.receipt.intent.is_none());
        let runtime = actor.enable_model_runtime(3).unwrap();
        assert!(runtime.runtime_enabled && runtime.body_storage);
        assert!(actor.team_catalog_setup_state().unwrap().team_enabled);
        assert_eq!(actor.enable_team_catalog(3).unwrap().revision, 3);
        assert!(matches!(
            actor.enable_team_catalog(2),
            Err(StoreError::RevisionConflict)
        ));
        let make_task = || TeamAction::CreateTask {
            kind: TaskKind::HumanManual,
            title: "Local review".into(),
            description: "No external execution".into(),
            dependencies: vec![],
        };
        let created = actor.mutate_team(team_scope, 3, make_task()).unwrap();
        assert_eq!(created.receipt.revision, 4);
        let text = "固定 synthetic user".repeat(300);
        let user = actor
            .append_user_message_body_local(4, chat_scope, &text)
            .unwrap()
            .request_id;
        let choice = model_selection(actor.read_model_context(chat_scope, user, 5).unwrap());
        // Synthetic durable admission only. No worker, endpoint, credential or
        // external request is constructed by this test.
        let admitted = actor
            .admit_model_run(5, chat_scope, user, choice.clone())
            .unwrap();
        let Some(Intent::Launch { key, fence }) = admitted.intent else {
            panic!("fixture missing trusted admission intent")
        };
        assert_eq!(admitted.revision, 6);
        let live = actor.read_team(team_scope, 6).unwrap();
        assert_eq!(live.tasks.len(), 1);
        assert!(matches!(
            actor.mutate_team(team_scope, 6, make_task()),
            Err(StoreError::Core(CoreError::InvalidPhase))
        ));
        assert_eq!(actor.read_team(team_scope, 6).unwrap(), live);
        assert_eq!(actor.snapshot().unwrap().revision, 6);
        let canceled = actor.cancel_model_admission(6, key).unwrap();
        assert_eq!(canceled.revision, 7);
        assert!(matches!(
            actor.mutate_team(team_scope, 7, make_task()),
            Err(StoreError::Core(CoreError::InvalidPhase))
        ));
        let ended = actor
            .record_model_end(7, key, fence, user, &choice, ModelEndReason::NotAttempted)
            .unwrap();
        assert_eq!(ended.revision, 8);
        assert!(ended.intent.is_none());
        let done = actor.mutate_team(team_scope, 8, make_task()).unwrap();
        assert_eq!(done.receipt.revision, 9);
        assert_eq!(done.snapshot.tasks.len(), 2);
        assert!(done.receipt.intent.is_none());
        assert!(HostProfile::open(&scratch.0).is_err());
        actor.shutdown().unwrap();
        let profile = scratch.0.join("profile-v1");
        assert!(profile.join(PRE_TEAM_V2_BACKUP).exists());
        assert!(!profile.join(PRE_RUNTIME_BACKUP).exists());
        assert!(!profile.join("provider-profiles-v1.sqlite3").exists());
        {
            let store = scratch.store();
            assert_eq!(schema_version(&store.conn).unwrap(), TEAM_VERSION);
            assert_eq!(store.head.revision, 9);
        }

        let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
        let reopened_team = actor.team_catalog_setup_state().unwrap();
        assert!(reopened_team.team_storage && !reopened_team.team_enabled);
        let reopened_runtime = actor.model_runtime_setup_state().unwrap();
        assert!(reopened_runtime.body_storage && !reopened_runtime.runtime_enabled);
        assert!(matches!(
            actor.read_team(team_scope, 9),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let transcript = actor
            .read_transcript(transcript_read(chat_scope, 9, 0, 10))
            .unwrap();
        assert_eq!(transcript.entries.len(), 1);
        assert_eq!(transcript.entries[0].text, text);
        let status = actor
            .read_model_for_user(chat_scope, user, 9)
            .unwrap()
            .unwrap();
        assert_eq!(status.termination, Some(ModelEndReason::NotAttempted));
        assert_eq!(status.run.phase, RunPhase::Closed);
        assert!(status.run.result_id.is_none());
        actor.enable_team_catalog(9).unwrap();
        assert_eq!(actor.read_team(team_scope, 9).unwrap(), done.snapshot);
        actor.enable_model_runtime(9).unwrap();
        assert!(actor.team_catalog_setup_state().unwrap().team_enabled);
        actor.shutdown().unwrap();

        // If model was enabled first after a restart, do not silently grant
        // team permission or begin a schema transition under a live worker.
        let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
        actor.enable_model_runtime(9).unwrap();
        assert!(matches!(
            actor.enable_team_catalog(9),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(!actor.team_catalog_setup_state().unwrap().team_enabled);
        actor.shutdown().unwrap();
    }

    #[test]
    fn team_explicit_version_cas_and_durable_readback() {
        use pixh_team::{Command as T, MemberKind, Scope, Status, TaskKind};
        let scratch = Scratch::new();
        let caps = HostCapabilities::default();
        let scope = Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 6)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        actor
            .append_user_message_local(2, transcript_scope(1, 1), "old inline")
            .unwrap();
        assert!(matches!(
            actor.read_team(scope, 3),
            Err(StoreError::CapabilitiesDisabled)
        ));
        actor.shutdown().unwrap();
        assert!(matches!(
            CatalogActor::open_with_team_catalog(scratch.profile(), caps),
            Err(StoreError::MigrationRequired)
        ));
        {
            let s = scratch.store();
            assert_eq!(schema_version(&s.conn).unwrap(), VERSION);
            assert_eq!(s.head.revision, 3)
        }
        let actor = CatalogActor::open_with_body_storage(scratch.profile(), caps).unwrap();
        let body = "界".repeat(1000);
        actor
            .append_user_message_body_local(3, transcript_scope(1, 1), &body)
            .unwrap();
        actor.shutdown().unwrap();
        let (old_head, old_rows, old_bodies) = {
            let s = scratch.store();
            assert_eq!(schema_version(&s.conn).unwrap(), BODY_VERSION);
            let rows = s
                .conn
                .query_row("SELECT count(*) FROM request_journal", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap();
            let bodies = s
                .conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap();
            (s.head, rows, bodies)
        };
        let actor = CatalogActor::open_with_team_catalog(scratch.profile(), caps).unwrap();
        assert!(HostProfile::open(&scratch.0).is_err());
        let empty = actor.read_team(scope, 4).unwrap();
        assert!(empty.members.is_empty() && empty.tasks.is_empty());
        let page = actor
            .read_transcript(transcript_read(transcript_scope(1, 1), 4, 0, 10))
            .unwrap();
        assert_eq!(page.entries[0].text, "old inline");
        assert_eq!(page.entries[1].text, body);
        let first = actor
            .mutate_team(
                scope,
                4,
                TeamAction::CreateMember {
                    kind: MemberKind::Human,
                    name: " Human ".into(),
                    role_label: "Reviewer".into(),
                },
            )
            .unwrap();
        assert_eq!(first.receipt.revision, 5);
        assert_eq!(first.receipt.intent, None);
        let human = first.snapshot.members[0].id;
        assert_eq!(human.get(), 5);
        let next = actor
            .mutate_team(
                scope,
                5,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: "Planned".into(),
                    role_label: "Builder".into(),
                },
            )
            .unwrap();
        let agent = next.snapshot.members[1].id;
        let first_task = actor
            .mutate_team(
                scope,
                6,
                TeamAction::CreateTask {
                    kind: TaskKind::HumanManual,
                    title: "Review".into(),
                    description: "actual instructions".into(),
                    dependencies: vec![],
                },
            )
            .unwrap();
        let review = first_task.snapshot.tasks[0].task.clone();
        let second = actor
            .mutate_team(
                scope,
                7,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: "Build".into(),
                    description: "future runtime".into(),
                    dependencies: vec![review.id],
                },
            )
            .unwrap();
        let build = second.snapshot.tasks[1].task.clone();
        assert_eq!(second.snapshot.tasks[1].status, Status::DependencyBlocked);
        let a = actor
            .mutate_team(
                scope,
                8,
                TeamAction::Change(T::Assign {
                    task: review.id,
                    expected_assignment_revision: review.assignment_revision,
                    member: Some(human),
                }),
            )
            .unwrap();
        let b = actor
            .mutate_team(
                scope,
                9,
                TeamAction::Change(T::Assign {
                    task: build.id,
                    expected_assignment_revision: build.assignment_revision,
                    member: Some(agent),
                }),
            )
            .unwrap();
        assert_eq!(a.snapshot.tasks[0].status, Status::ReadyManual);
        assert_eq!(b.snapshot.tasks[1].status, Status::DependencyBlocked);
        let changed = actor
            .mutate_team(
                scope,
                10,
                TeamAction::Change(T::CompleteHumanTask {
                    task: review.id,
                    expected_task_revision: a.snapshot.tasks[0].task.modified_revision,
                }),
            )
            .unwrap();
        assert_eq!(changed.snapshot.tasks[0].status, Status::ManualCompleted);
        assert_eq!(
            changed.snapshot.tasks[1].status,
            Status::ExecutionPrerequisitesMet
        );
        assert_eq!(changed.receipt.intent, None);
        assert!(actor.snapshot().unwrap().runs.is_empty());
        assert!(matches!(
            actor.mutate_team(
                scope,
                11,
                TeamAction::Change(T::CompleteHumanTask {
                    task: build.id,
                    expected_task_revision: b.snapshot.tasks[1].task.modified_revision
                })
            ),
            Err(StoreError::InvalidInput)
        ));
        assert!(matches!(
            actor.read_team(
                Scope {
                    workspace: wid(1),
                    epoch: epoch(2)
                },
                11
            ),
            Err(StoreError::Core(CoreError::ScopeMismatch))
        ));
        assert!(matches!(
            actor.read_team(scope, 10),
            Err(StoreError::RevisionConflict)
        ));
        actor.shutdown().unwrap();
        let expected = changed.snapshot;
        let normal = CatalogActor::open(scratch.profile(), caps).unwrap();
        assert!(matches!(
            normal.read_team(scope, 11),
            Err(StoreError::CapabilitiesDisabled)
        ));
        normal.shutdown().unwrap();
        let actor = CatalogActor::open_with_team_catalog(scratch.profile(), caps).unwrap();
        assert_eq!(actor.read_team(scope, 11).unwrap(), expected);
        actor.shutdown().unwrap();
        let s = scratch.store();
        assert_eq!(schema_version(&s.conn).unwrap(), TEAM_VERSION);
        assert_eq!(s.head.revision, 11);
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            old_bodies
        );
        assert_eq!(
            s.conn
                .query_row("SELECT count(*) FROM request_journal", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            old_rows + 7
        );
        let original_digest: Vec<u8> = s
            .conn
            .query_row(
                "SELECT digest FROM request_journal WHERE seq=?1",
                [old_head.entries as i64],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(original_digest, old_head.digest);
    }

    #[test]
    fn team_concurrent_cas_noop_canonical_and_tamper() {
        use pixh_team::{Command as T, MemberKind, Scope};
        let scratch = Scratch::new();
        let scope = Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        let actor =
            CatalogActor::open_with_team_catalog(scratch.profile(), HostCapabilities::default())
                .unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 2)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        let results = std::thread::scope(|s| {
            let one = s.spawn(|| {
                actor.mutate_team(
                    scope,
                    2,
                    TeamAction::CreateMember {
                        kind: MemberKind::Human,
                        name: "One".into(),
                        role_label: "Human".into(),
                    },
                )
            });
            let two = s.spawn(|| {
                actor.mutate_team(
                    scope,
                    2,
                    TeamAction::CreateMember {
                        kind: MemberKind::Human,
                        name: "Two".into(),
                        role_label: "Human".into(),
                    },
                )
            });
            [one.join().unwrap(), two.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Err(StoreError::RevisionConflict)))
                .count(),
            1
        );
        let member = actor.read_team(scope, 3).unwrap().members[0].clone();
        assert_eq!(member.id.get(), 3);
        let no = actor
            .mutate_team(
                scope,
                3,
                TeamAction::Change(T::EditMember {
                    id: member.id,
                    expected_config_revision: member.config_revision,
                    name: member.name.clone(),
                    role_label: member.role_label.clone(),
                }),
            )
            .unwrap();
        assert_eq!(no.receipt.disposition, Disposition::NoChange);
        assert_eq!(no.receipt.revision, 3);
        assert_eq!(no.snapshot.members.len(), 1);
        assert!(matches!(
            actor.mutate_team(
                scope,
                3,
                TeamAction::Change(T::CreateMember {
                    id: pixh_team::MemberId::new(99).unwrap(),
                    kind: MemberKind::Human,
                    name: "Fake".into(),
                    role_label: "No".into()
                })
            ),
            Err(StoreError::InvalidInput)
        ));
        actor.shutdown().unwrap();
        let mut s = scratch.store();
        let record = team::TeamWrite::new(
            scope,
            T::EditMember {
                id: member.id,
                expected_config_revision: member.config_revision,
                name: "Edited".into(),
                role_label: member.role_label,
            },
        )
        .unwrap();
        let changed = s
            .execute(
                Some(rid(100)),
                3,
                |_| Ok(Record::Team(record.clone())),
                true,
            )
            .unwrap();
        assert_eq!(changed.revision, 4);
        let duplicate = s
            .execute(Some(rid(100)), 3, |_| Ok(Record::Team(record)), true)
            .unwrap();
        assert_eq!(duplicate.disposition, Disposition::AlreadyCommitted);
        assert_eq!(duplicate.intent, None);
        let payload: Vec<u8> = s
            .conn
            .query_row("SELECT payload FROM request_journal WHERE seq=3", [], |r| {
                r.get(0)
            })
            .unwrap();
        let mut corrupt = payload;
        corrupt[0] = 99;
        s.conn
            .execute(
                "UPDATE request_journal SET payload=?1 WHERE seq=3",
                [corrupt],
            )
            .unwrap();
        drop(s);
        assert!(matches!(
            CatalogStore::open(scratch.profile()),
            Err(StoreError::CorruptState)
        ));
    }

    #[test]
    fn team_migration_corrupt_v3_refuses_and_keeps_version() {
        let scratch = Scratch::new();
        let mut s = CatalogStore::open_mode(scratch.profile(), true).unwrap();
        create(&mut s, 1, "Desk");
        s.conn
            .execute(
                "UPDATE request_journal SET digest=zeroblob(32) WHERE seq=1",
                [],
            )
            .unwrap();
        drop(s);
        assert!(matches!(
            CatalogActor::open_with_team_catalog(scratch.profile(), HostCapabilities::default()),
            Err(StoreError::CorruptState)
        ));
        let profile = scratch.profile();
        let conn = Connection::open(profile.root().join(DB)).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), BODY_VERSION);
    }
    #[test]
    fn team_migration_and_write_process_exit_reconcile_without_execution() {
        let scratch = Scratch::new();
        let mut s = CatalogStore::open_mode(scratch.profile(), true).unwrap();
        create(&mut s, 1, "Desk");
        s.execute(None, 1, |_| Ok(Record::Select(Some(wid(1)))), false)
            .unwrap();
        let head = s.head;
        drop(s);
        crash(&scratch, "team-migration-before", 83);
        let s = scratch.store();
        assert_eq!(schema_version(&s.conn).unwrap(), BODY_VERSION);
        assert_eq!(s.head, head);
        drop(s);
        crash(&scratch, "team-migration-after", 84);
        let s = scratch.store();
        assert_eq!(schema_version(&s.conn).unwrap(), TEAM_VERSION);
        assert_eq!(s.head, head);
        drop(s);
        let scope = pixh_team::Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        crash(&scratch, "team-before", 85);
        let s = scratch.store();
        assert_eq!(s.head, head);
        assert!(team::read(&s.state, scope, 2).unwrap().members.is_empty());
        drop(s);
        crash(&scratch, "team-after", 86);
        let mut s = scratch.store();
        let snap = team::read(&s.state, scope, 3).unwrap();
        assert_eq!(snap.members.len(), 1);
        assert_eq!(snap.members[0].id.get(), 3);
        let command = pixh_team::Command::CreateMember {
            id: pixh_team::MemberId::new(3).unwrap(),
            kind: pixh_team::MemberKind::Human,
            name: "Synthetic".into(),
            role_label: "Review".into(),
        };
        let record = Record::Team(team::TeamWrite::new(scope, command).unwrap());
        let receipt = s.execute(Some(rid(90)), 2, |_| Ok(record), true).unwrap();
        assert_eq!(receipt.disposition, Disposition::AlreadyCommitted);
        assert_eq!(receipt.intent, None);
        assert_eq!(team::read(&s.state, scope, 3).unwrap(), snap);
        assert!(s.state.desks[&wid(1)].workspace.list().next().is_none());
    }
    #[test]
    fn manual_team_lifecycle_crash_reopen_and_exact_cas() {
        use pixh_team::{Command as T, MemberKind, Scope, Status, TaskKind};
        let scratch = Scratch::new();
        let caps = HostCapabilities::default();
        let scope = Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        let actor = CatalogActor::open_with_team_catalog(scratch.profile(), caps).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 2)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        let member = actor
            .mutate_team(
                scope,
                2,
                TeamAction::CreateMember {
                    kind: MemberKind::Human,
                    name: "Synthetic".into(),
                    role_label: "Review".into(),
                },
            )
            .unwrap()
            .snapshot
            .members[0]
            .id;
        let first = actor
            .mutate_team(
                scope,
                3,
                TeamAction::CreateTask {
                    kind: TaskKind::HumanManual,
                    title: "Review".into(),
                    description: "Fixed local work".into(),
                    dependencies: vec![],
                },
            )
            .unwrap()
            .snapshot
            .tasks[0]
            .task
            .clone();
        assert_eq!(first.id.get(), 4);
        actor
            .mutate_team(
                scope,
                4,
                TeamAction::Change(T::Assign {
                    task: first.id,
                    expected_assignment_revision: first.assignment_revision,
                    member: Some(member),
                }),
            )
            .unwrap();
        let second = actor
            .mutate_team(
                scope,
                5,
                TeamAction::CreateTask {
                    kind: TaskKind::HumanManual,
                    title: "Dependent".into(),
                    description: "Wait for completion".into(),
                    dependencies: vec![first.id],
                },
            )
            .unwrap()
            .snapshot
            .tasks[1]
            .task
            .clone();
        let staged = actor
            .mutate_team(
                scope,
                6,
                TeamAction::Change(T::Assign {
                    task: second.id,
                    expected_assignment_revision: second.assignment_revision,
                    member: Some(member),
                }),
            )
            .unwrap();
        assert_eq!(staged.snapshot.tasks[0].status, Status::ReadyManual);
        assert_eq!(staged.snapshot.tasks[1].status, Status::DependencyBlocked);
        assert!(actor.snapshot().unwrap().runs.is_empty());
        let ready = staged.snapshot;
        actor.shutdown().unwrap();
        crash(&scratch, "team-start-before", 91);
        {
            let s = scratch.store();
            assert_eq!(s.head.revision, 7);
            assert_eq!(team::read(&s.state, scope, 7).unwrap(), ready);
        }
        crash(&scratch, "team-start-after", 92);
        let started = {
            let mut s = scratch.store();
            assert_eq!(s.head.revision, 8);
            let snap = team::read(&s.state, scope, 8).unwrap();
            assert_eq!(snap.tasks[0].status, Status::ManualInProgress);
            assert_eq!(snap.tasks[0].task.manual_started_revision, Some(8));
            assert_eq!(snap.tasks[0].task.manual_completed_revision, None);
            assert_eq!(snap.tasks[1].blocked_by, vec![first.id]);
            let record = Record::Team(
                team::TeamWrite::new(
                    scope,
                    T::StartHumanTask {
                        task: first.id,
                        expected_task_revision: 5,
                    },
                )
                .unwrap(),
            );
            let receipt = s.execute(Some(rid(90)), 7, |_| Ok(record), true).unwrap();
            assert_eq!(receipt.disposition, Disposition::AlreadyCommitted);
            assert_eq!(receipt.intent, None);
            snap
        };
        crash(&scratch, "team-cancel-before", 93);
        {
            let s = scratch.store();
            assert_eq!(s.head.revision, 8);
            assert_eq!(team::read(&s.state, scope, 8).unwrap(), started);
        }
        crash(&scratch, "team-cancel-after", 94);
        let actor = CatalogActor::open_with_team_catalog(scratch.profile(), caps).unwrap();
        let canceled = actor.read_team(scope, 9).unwrap();
        assert_eq!(canceled.tasks[0].task.manual_started_revision, Some(8));
        assert_eq!(canceled.tasks[0].task.manual_canceled_revision, Some(9));
        assert_eq!(canceled.tasks[0].task.manual_completed_revision, None);
        assert_eq!(canceled.tasks[0].status, Status::ManualCanceled);
        assert_eq!(canceled.tasks[1].status, Status::DependencyBlocked);
        assert!(actor.snapshot().unwrap().runs.is_empty());
        for (revision, task_revision) in [(8, 9), (9, 8)] {
            assert!(matches!(
                actor.mutate_team(
                    scope,
                    revision,
                    TeamAction::Change(T::CompleteHumanTask {
                        task: first.id,
                        expected_task_revision: task_revision,
                    })
                ),
                Err(StoreError::RevisionConflict)
            ));
        }
        assert!(matches!(
            actor.mutate_team(
                scope,
                9,
                TeamAction::Change(T::CompleteHumanTask {
                    task: first.id,
                    expected_task_revision: 9,
                })
            ),
            Err(StoreError::InvalidInput)
        ));
        assert_eq!(actor.read_team(scope, 9).unwrap(), canceled);
        actor.shutdown().unwrap();
    }

    #[test]
    fn team_v4_preserves_existing_v3_model_bindings_results_and_body_rows() {
        let scratch = Scratch::new();
        let scope = transcript_scope(1, 1);
        let actor =
            CatalogActor::open_with_body_storage(scratch.profile(), runtime_caps()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 2)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        let user = actor
            .append_user_message_body_local(2, scope, "fixed synthetic body user")
            .unwrap()
            .request_id;
        let choice = model_selection(actor.read_model_context(scope, user, 3).unwrap());
        let admission = actor
            .admit_model_run(3, scope, user, choice.clone())
            .unwrap();
        let Some(Intent::Launch { key, fence }) = admission.intent else {
            panic!("fixture missing trusted data intent")
        };
        let reply = "固定回答🙂".repeat(500);
        let settled = actor
            .record_confirmed_model_reply(4, key, fence, user, &choice, &reply)
            .unwrap();
        assert_eq!(settled.revision, 5);
        assert!(settled.intent.is_none());
        actor.shutdown().unwrap();
        let (before, head) = {
            let s = scratch.store();
            assert_eq!(schema_version(&s.conn).unwrap(), BODY_VERSION);
            (s.state.clone(), s.head)
        };
        let actor =
            CatalogActor::open_with_team_catalog(scratch.profile(), HostCapabilities::default())
                .unwrap();
        assert!(
            actor
                .read_team(
                    pixh_team::Scope {
                        workspace: wid(1),
                        epoch: epoch(1)
                    },
                    5
                )
                .unwrap()
                .tasks
                .is_empty()
        );
        let page = actor
            .read_transcript(transcript_read(scope, 5, 0, 10))
            .unwrap();
        assert_eq!(page.entries[1].text, reply);
        assert_eq!(page.entries[1].reply_to, Some(user.get().to_string()));
        actor.shutdown().unwrap();
        let s = scratch.store();
        assert_eq!(schema_version(&s.conn).unwrap(), TEAM_VERSION);
        assert_eq!(s.state, before);
        assert_eq!(s.head, head);
    }
    #[test]
    fn staged_team_queue_actor_atomic_v5_and_reopen_without_dispatch() {
        use pixh_team::{Command as TeamCommand, MemberKind, Scope, TaskKind};
        let scratch = Scratch::new();
        let caps = HostCapabilities::default();
        let scope = Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 2)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        actor.enable_team_catalog(2).unwrap();
        let created = actor
            .mutate_team(
                scope,
                2,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: "Fixture seat".into(),
                    role_label: "Reviewer".into(),
                },
            )
            .unwrap();
        let member = created.snapshot.members[0].clone();
        let created = actor
            .mutate_team(
                scope,
                3,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: "Fixture task".into(),
                    description: "Synthetic only".into(),
                    dependencies: vec![],
                },
            )
            .unwrap();
        let task = created.snapshot.tasks[0].task.clone();
        let assigned = actor
            .mutate_team(
                scope,
                4,
                TeamAction::Change(TeamCommand::Assign {
                    task: task.id,
                    expected_assignment_revision: task.assignment_revision,
                    member: Some(member.id),
                }),
            )
            .unwrap();
        let task = assigned.snapshot.tasks[0].task.clone();
        let expected = team_dispatch::TaskExpectation {
            scope,
            task: task.id,
            task_revision: task.modified_revision,
            assignment_revision: task.assignment_revision,
            dependency_revision: task.dependency_revision,
            member: member.id,
            member_revision: member.config_revision,
        };
        let selection = ModelSelection {
            profile_id: 1,
            profile_revision: 1,
            model: "fixture-model".into(),
            context_sha256: [2; 32],
        };
        let request_hash = [3; 32];
        assert!(matches!(
            actor.team_queue_fixture(5, expected.clone(), selection.clone(), request_hash),
            Err(StoreError::MigrationRequired)
        ));
        actor.shutdown().unwrap();
        let (old_state, old_head, old_bytes, backup) = {
            let store = scratch.store();
            assert_eq!(schema_version(&store.conn).unwrap(), TEAM_VERSION);
            (
                store.state.clone(),
                store.head,
                private_database_bytes(&store.profile.root().join(DB)).unwrap(),
                store.profile.root().join(PRE_TEAM_QUEUE_V4_BACKUP),
            )
        };
        let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
        actor.enable_team_catalog(5).unwrap();
        assert!(matches!(
            actor.enable_team_queue_fixture(4),
            Err(StoreError::RevisionConflict)
        ));
        actor.enable_team_queue_fixture(5).unwrap();
        assert_eq!(actor.snapshot().unwrap().revision, 5);
        assert_eq!(private_database_bytes(&backup).unwrap(), old_bytes);
        assert!(
            actor
                .team_queue_fixture(4, expected.clone(), selection.clone(), request_hash)
                .is_err()
        );
        let (receipt, binding) = actor
            .team_queue_fixture(5, expected.clone(), selection.clone(), request_hash)
            .unwrap();
        assert_eq!(receipt.revision, 6);
        assert_eq!(receipt.intent, None);
        assert_eq!(binding.task, expected);
        assert_eq!(binding.selection, selection);
        assert_eq!(binding.request_sha256, request_hash);
        assert_eq!(
            actor.team_queue_read_fixture(scope, 6, task.id).unwrap(),
            Some(binding.clone())
        );
        let snapshot = actor.snapshot().unwrap();
        assert_eq!(snapshot.runs.len(), 1);
        assert_eq!(snapshot.runs[0].phase, "queued");
        assert!(!snapshot.capabilities.runtime);
        assert!(
            actor
                .team_queue_fixture(5, expected.clone(), selection.clone(), request_hash)
                .is_err()
        );
        assert!(
            actor
                .team_queue_fixture(6, expected.clone(), selection.clone(), request_hash)
                .is_err()
        );
        assert!(actor.cancel_queued_local(binding.key, 6).is_err());
        assert!(
            actor
                .mutate_team(
                    scope,
                    6,
                    TeamAction::Change(TeamCommand::EditMember {
                        id: member.id,
                        expected_config_revision: member.config_revision,
                        name: "Changed".into(),
                        role_label: "Reviewer".into(),
                    })
                )
                .is_err()
        );
        assert_eq!(actor.snapshot().unwrap().revision, 6);
        actor.shutdown().unwrap();
        {
            let mut store = scratch.store();
            assert_eq!(schema_version(&store.conn).unwrap(), TEAM_QUEUE_VERSION);
            assert_eq!(store.head.entries, old_head.entries + 1);
            assert_eq!(store.head.revision, old_head.revision + 1);
            assert_eq!(
                store.state.desks[&wid(1)].team,
                old_state.desks[&wid(1)].team
            );
            let record = old_state
                .team_queue_record(5, expected, selection, request_hash)
                .unwrap();
            let raw = encode_record(&record);
            assert_eq!(raw[0], 10);
            assert_eq!(
                decode_record(
                    &raw,
                    &old_state,
                    &store.conn,
                    receipt.request_id,
                    TEAM_QUEUE_VERSION
                )
                .unwrap(),
                record
            );
            assert!(
                decode_record(
                    &raw,
                    &old_state,
                    &store.conn,
                    receipt.request_id,
                    TEAM_VERSION
                )
                .is_err()
            );
            let duplicate = store
                .execute(Some(receipt.request_id), 5, |_| Ok(record), true)
                .unwrap();
            assert_eq!(duplicate.disposition, Disposition::AlreadyCommitted);
            assert_eq!(duplicate.intent, None);
            assert_eq!(store.head.entries, old_head.entries + 1);
        }
        let actor = CatalogActor::open(scratch.profile(), caps).unwrap();
        assert!(!actor.team_catalog_setup_state().unwrap().team_enabled);
        assert_eq!(
            actor.team_queue_read_fixture(scope, 6, task.id).unwrap(),
            Some(binding.clone())
        );
        let canceled = actor.team_queue_cancel_fixture(6, binding.key).unwrap();
        assert_eq!(canceled.revision, 7);
        assert_eq!(canceled.intent, None);
        assert!(actor.team_queue_cancel_fixture(7, binding.key).is_err());
        actor.shutdown().unwrap();
        let store = scratch.store();
        assert_eq!(store.head.entries, old_head.entries + 2);
        let run = store.state.desks[&wid(1)]
            .workspace
            .get(binding.key)
            .unwrap();
        assert_eq!(run.phase, RunPhase::Closed);
        assert!(run.result_id.is_none());
        assert_eq!(
            store.state.desks[&wid(1)].team_runs.get(task.id),
            Some(&binding)
        );
    }

    fn fixed_team_queue_record(state: &Catalog) -> Record {
        let scope = pixh_team::Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        assert_eq!(state.revision, 5);
        assert_eq!(state.selected, Some(wid(1)));
        let desk = &state.desks[&wid(1)];
        let snap = desk.team.read(scope, 5, 5).unwrap();
        assert_eq!(snap.members.len(), 1);
        assert_eq!(snap.tasks.len(), 1);
        let member = &snap.members[0];
        let task = &snap.tasks[0].task;
        assert_eq!(member.name, "Fixture seat");
        assert_eq!(task.title, "Fixture task");
        state
            .team_queue_record(
                5,
                team_dispatch::TaskExpectation {
                    scope,
                    task: task.id,
                    task_revision: task.modified_revision,
                    assignment_revision: task.assignment_revision,
                    dependency_revision: task.dependency_revision,
                    member: member.id,
                    member_revision: member.config_revision,
                },
                ModelSelection {
                    profile_id: 1,
                    profile_revision: 1,
                    model: "fixture-model".into(),
                    context_sha256: [2; 32],
                },
                [3; 32],
            )
            .unwrap()
    }

    #[test]
    fn staged_team_queue_crash_before_and_after_commit_is_atomic() {
        use pixh_team::{Command as T, MemberKind, Scope, TaskKind};
        let scratch = Scratch::new();
        let scope = Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 2)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        actor.enable_team_catalog(2).unwrap();
        let member = actor
            .mutate_team(
                scope,
                2,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: "Fixture seat".into(),
                    role_label: "Reviewer".into(),
                },
            )
            .unwrap()
            .snapshot
            .members[0]
            .id;
        let created = actor
            .mutate_team(
                scope,
                3,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: "Fixture task".into(),
                    description: "Synthetic only".into(),
                    dependencies: vec![],
                },
            )
            .unwrap();
        let task = &created.snapshot.tasks[0].task;
        actor
            .mutate_team(
                scope,
                4,
                TeamAction::Change(T::Assign {
                    task: task.id,
                    expected_assignment_revision: task.assignment_revision,
                    member: Some(member),
                }),
            )
            .unwrap();
        actor.enable_team_queue_fixture(5).unwrap();
        actor.shutdown().unwrap();
        let (before, head, record) = {
            let store = scratch.store();
            (
                store.state.clone(),
                store.head,
                fixed_team_queue_record(&store.state),
            )
        };
        crash(&scratch, "team-queue-before", 95);
        {
            let store = scratch.store();
            assert_eq!(store.state, before);
            assert_eq!(store.head, head);
        }
        crash(&scratch, "team-queue-after", 96);
        let mut store = scratch.store();
        assert_eq!(store.head.entries, head.entries + 1);
        assert_eq!(store.head.revision, head.revision + 1);
        let Record::TeamQueue(write) = &record else {
            panic!("fixture record")
        };
        let binding = &write.binding;
        assert_eq!(
            store.state.desks[&wid(1)].team_runs.get(binding.task.task),
            Some(binding)
        );
        let run = store.state.desks[&wid(1)]
            .workspace
            .get(binding.key)
            .unwrap();
        assert_eq!(run.phase, RunPhase::Queued);
        assert!(run.fence.is_none() && run.result_id.is_none());
        let receipt = store
            .execute(Some(rid(90)), 5, |_| Ok(record.clone()), true)
            .unwrap();
        assert_eq!(receipt.disposition, Disposition::AlreadyCommitted);
        assert!(receipt.intent.is_none());
        assert_eq!(store.head.entries, head.entries + 1);
    }
    fn fixed_team_arm_record(state: &Catalog) -> team_dispatch::ArmRecord {
        assert_eq!(state.revision, 6);
        assert_eq!(state.selected, Some(wid(1)));
        let desk = &state.desks[&wid(1)];
        let scope = pixh_team::Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        let snap = desk.team.read(scope, 6, 6).unwrap();
        assert_eq!(snap.tasks.len(), 1);
        let task = &snap.tasks[0].task;
        assert_eq!(task.title, "Fixture task");
        let binding = desk.team_runs.get(task.id).unwrap();
        assert_eq!(binding.selection.model, "fixture-model");
        assert_eq!(binding.request_sha256, [3; 32]);
        team_dispatch::ArmRecord {
            key: binding.key,
            task: task.id,
            approval_revision: 6,
            workspace_revision: desk.workspace.revision(),
            selection_sha256: binding.selection.digest(),
            request_sha256: binding.request_sha256,
        }
    }

    fn staged_team_arm_queue(
        scratch: &Scratch,
    ) -> (
        CatalogActor,
        team_dispatch::Binding,
        team_dispatch::ArmRecord,
    ) {
        use pixh_team::{Command as T, MemberKind, Scope, TaskKind};
        let scope = Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 2)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        actor.enable_team_catalog(2).unwrap();
        let member = actor
            .mutate_team(
                scope,
                2,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: "Fixture seat".into(),
                    role_label: "Reviewer".into(),
                },
            )
            .unwrap()
            .snapshot
            .members[0]
            .clone();
        let created = actor
            .mutate_team(
                scope,
                3,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: "Fixture task".into(),
                    description: "Synthetic only".into(),
                    dependencies: vec![],
                },
            )
            .unwrap();
        let task = &created.snapshot.tasks[0].task;
        let assigned = actor
            .mutate_team(
                scope,
                4,
                TeamAction::Change(T::Assign {
                    task: task.id,
                    expected_assignment_revision: task.assignment_revision,
                    member: Some(member.id),
                }),
            )
            .unwrap();
        let task = &assigned.snapshot.tasks[0].task;
        actor.enable_team_queue_fixture(5).unwrap();
        let (receipt, binding) = actor
            .team_queue_fixture(
                5,
                team_dispatch::TaskExpectation {
                    scope,
                    task: task.id,
                    task_revision: task.modified_revision,
                    assignment_revision: task.assignment_revision,
                    dependency_revision: task.dependency_revision,
                    member: member.id,
                    member_revision: member.config_revision,
                },
                ModelSelection {
                    profile_id: 1,
                    profile_revision: 1,
                    model: "fixture-model".into(),
                    context_sha256: [2; 32],
                },
                [3; 32],
            )
            .unwrap();
        assert_eq!(receipt.revision, 6);
        assert!(receipt.intent.is_none());
        let record = team_dispatch::ArmRecord {
            key: binding.key,
            task: task.id,
            approval_revision: 6,
            workspace_revision: 1,
            selection_sha256: binding.selection.digest(),
            request_sha256: binding.request_sha256,
        };
        (actor, binding, record)
    }

    #[cfg(not(feature = "project-tool-product"))]
    #[test]
    fn old_reader_does_not_recognize_project_schema() {
        assert!(!known_schema(7));
        assert!(!has_body_schema(7));
        let scratch = Scratch::new();
        let store = scratch.store();
        store.conn.pragma_update(None, "user_version", 7).unwrap();
        let root = store.profile.root().to_owned();
        drop(store);
        let bytes = fs::read(root.join(DB)).unwrap();
        assert!(matches!(
            CatalogStore::open(scratch.profile()),
            Err(StoreError::UnsupportedSchema)
        ));
        assert_eq!(fs::read(root.join(DB)).unwrap(), bytes);
    }

    #[cfg(feature = "project-tool-product")]
    fn private_project_queue_fixture(
        scratch: &Scratch,
    ) -> (
        CatalogStore,
        team_dispatch::Binding,
        project_queue::QueueRecord,
    ) {
        use pixh_team::{Command as T, Scope, TaskKind};
        use pixh_tool_broker::durable::ProjectFact;
        let (actor, old_binding, _) = staged_team_arm_queue(scratch);
        actor.team_queue_cancel_fixture(6, old_binding.key).unwrap();
        let scope = Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        actor
            .append_user_message_body_local(
                7,
                TranscriptScope {
                    workspace: scope.workspace,
                    epoch: scope.epoch,
                },
                &"legacy retained body ".repeat(200),
            )
            .unwrap();
        let created = actor
            .mutate_team(
                scope,
                8,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: "Project fixture task".into(),
                    description: "Synthetic project mode, no live grant".into(),
                    dependencies: vec![],
                },
            )
            .unwrap();
        let task = created
            .snapshot
            .tasks
            .iter()
            .find(|t| t.task.title == "Project fixture task")
            .unwrap()
            .task
            .clone();
        let member = old_binding.task.member;
        actor
            .mutate_team(
                scope,
                9,
                TeamAction::Change(T::Assign {
                    task: task.id,
                    expected_assignment_revision: task.assignment_revision,
                    member: Some(member),
                }),
            )
            .unwrap();
        actor.shutdown().unwrap();

        let mut store = scratch.store();
        // A prior, ordinary tag17 fact is required. The private fixture has
        // no provider or project access; these are historical typed records.
        store
            .execute(
                None,
                10,
                |_| {
                    Ok(Record::TeamMemberProfile(team_member_profile::Write {
                        expected_binding_revision: None,
                        binding: team_member_profile::TeamMemberProfileBinding {
                            scope,
                            member,
                            member_revision: old_binding.task.member_revision,
                            binding_revision: 11,
                            provider_catalog_revision: 1,
                            profile: ProviderVersion { id: 1, revision: 1 },
                            model: "fixture-model".into(),
                        },
                    }))
                },
                true,
            )
            .unwrap();
        let snapshot = store.state.desks[&wid(1)].team.read(scope, 11, 11).unwrap();
        let task = &snapshot
            .tasks
            .iter()
            .find(|t| t.task.id == task.id)
            .unwrap()
            .task;
        let Record::TeamQueue(queue) = store
            .state
            .team_queue_record(
                11,
                team_dispatch::TaskExpectation {
                    scope,
                    task: task.id,
                    task_revision: task.modified_revision,
                    assignment_revision: task.assignment_revision,
                    dependency_revision: task.dependency_revision,
                    member,
                    member_revision: old_binding.task.member_revision,
                },
                old_binding.selection.clone(),
                [9; 32],
            )
            .unwrap()
        else {
            panic!("fixture queue")
        };
        let write = project_queue::QueueRecord {
            queue,
            mode: project_queue::HistoricalProjectMode {
                member_binding_revision: 11,
                grant: ProjectFact {
                    grant_id: 77,
                    revision: 2,
                    scope_sha256: [7; 32],
                },
            },
        };
        (store, old_binding, write)
    }

    #[cfg(all(
        feature = "provider-protocol-journal",
        feature = "project-tool-product",
        feature = "team-execution-product"
    ))]
    #[test]
    fn unified_candidate_replays_existing_v5_team_source_without_mutation() {
        let scratch = Scratch::new();
        let (store, _, _) = private_project_queue_fixture(&scratch);
        assert_eq!(schema_version(&store.conn).unwrap(), TEAM_QUEUE_VERSION);
        drop(store);
        unified_read_candidate::assert_fixture(
            scratch.profile(),
            TEAM_QUEUE_VERSION,
            &[1, 2, 5, 9, 10, 11, 17],
        );
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_project_queue_v7_migration_codec_and_replay_are_one_record() {
        let scratch = Scratch::new();
        let (mut store, old_binding, write) = private_project_queue_fixture(&scratch);
        let binding = write.queue.binding.clone();
        let record = Record::ProjectTeamQueue(write.clone());
        let raw = encode_record(&record);
        assert_eq!(raw[0], 23);
        assert_eq!(raw[1], 10);
        assert_eq!(project_queue::QueueRecord::decode(&raw).unwrap(), write);
        for end in 0..raw.len() {
            assert!(project_queue::QueueRecord::decode(&raw[..end]).is_err());
        }
        let mut extra = raw.clone();
        extra.push(0);
        assert!(project_queue::QueueRecord::decode(&extra).is_err());
        for version in [VERSION, BODY_VERSION, TEAM_VERSION, TEAM_QUEUE_VERSION, 6] {
            assert!(decode_record(&raw, &store.state, &store.conn, rid(90), version).is_err());
        }
        let mut unimplemented = raw.clone();
        unimplemented[0] = 34;
        assert!(
            decode_record(
                &unimplemented,
                &store.state,
                &store.conn,
                rid(90),
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        for field in 0..4 {
            let mut invalid = write.clone();
            match field {
                0 => invalid.mode.grant.grant_id = 0,
                1 => invalid.mode.grant.revision = MAX_REV + 1,
                2 => invalid.mode.grant.scope_sha256 = [0; 32],
                _ => invalid.queue.binding.request_sha256 = [0; 32],
            }
            assert!(
                project_queue::QueueRecord::decode(&encode_record(&Record::ProjectTeamQueue(
                    invalid
                )))
                .is_err()
            );
        }
        let before = store.state.clone();
        let head = store.head;
        let root = store.profile.root().to_owned();
        assert!(matches!(
            store.execute(Some(rid(90)), 11, |_| Ok(record.clone()), true),
            Err(StoreError::MigrationRequired)
        ));
        assert_eq!(store.state, before);
        assert_eq!(store.head, head);
        let bytes = fs::read(root.join(DB)).unwrap();
        store
            .enable_catalog_schema(11, OpenMode::ProjectToolProduct)
            .unwrap();
        assert_eq!(schema_version(&store.conn).unwrap(), PRODUCT_TOOL_VERSION);
        assert_eq!(store.state, before);
        assert_eq!(store.head, head);
        assert_eq!(
            fs::read(root.join(PRE_PROJECT_TOOL_V5_BACKUP)).unwrap(),
            bytes
        );
        assert!(store.state.desks[&wid(1)].project_runs.is_empty());

        let mut wrong_prior = write.clone();
        wrong_prior.mode.member_binding_revision -= 1;
        assert!(matches!(
            store
                .state
                .propose(rid(90), &Record::ProjectTeamQueue(wrong_prior)),
            Err(StoreError::InvalidInput)
        ));
        // Actual staged write is rolled back before the sole committed request.
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let staged = plan_tx(
                &tx,
                &store.state,
                store.head,
                Some(rid(90)),
                11,
                |_| Ok(record.clone()),
                true,
            )
            .unwrap();
            assert!(matches!(staged, Plan::New(_)));
            tx.rollback().unwrap();
        }
        let (rolled_back, rolled_head) = reconstruct(&store.conn).unwrap();
        assert_eq!(rolled_back, before);
        assert_eq!(rolled_head, head);
        let receipt = store
            .execute(Some(rid(90)), 11, |_| Ok(record.clone()), true)
            .unwrap();
        assert_eq!(receipt.revision, 12);
        assert!(receipt.intent.is_none());
        assert_eq!(store.head.entries, head.entries + 1);
        let desk = &store.state.desks[&wid(1)];
        assert_eq!(
            desk.project_runs.get(&binding.key.run).map(|p| p.mode),
            Some(write.mode)
        );
        assert!(!desk.project_runs.contains_key(&old_binding.key.run));
        assert_eq!(desk.team_runs.get(binding.task.task), Some(&binding));
        let queued = desk.workspace.get(binding.key).unwrap();
        assert_eq!(queued.phase, RunPhase::Queued);
        assert!(queued.fence.is_none() && queued.result_id.is_none());

        let arm = team_dispatch::ArmRecord {
            key: binding.key,
            task: binding.task.task,
            approval_revision: 12,
            workspace_revision: desk.workspace.revision(),
            selection_sha256: binding.selection.digest(),
            request_sha256: binding.request_sha256,
        };
        assert!(matches!(
            store.state.propose(rid(91), &Record::TeamArm(arm)),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let target = team_dispatch::FencedTarget::from_binding(
            &binding,
            pixh_core::DispatchFence::from_persisted(1).unwrap(),
        );
        assert!(matches!(
            store.state.propose(
                rid(91),
                &Record::TeamSettlement(team_dispatch::Settlement::End {
                    target,
                    reason: ModelEndReason::RemoteOutcomeUnknown
                })
            ),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let after = store.state.clone();
        let after_head = store.head;
        drop(store);
        let mut store = scratch.store();
        assert_eq!(store.state, after);
        assert_eq!(store.head, after_head);
        let same = store
            .execute(Some(rid(90)), 11, |_| Ok(record), true)
            .unwrap();
        assert_eq!(same.disposition, Disposition::AlreadyCommitted);
        assert!(same.intent.is_none());
        let workspace_revision = store.state.desks[&wid(1)].workspace.revision();
        let cancel = store
            .execute(
                None,
                12,
                |_| {
                    Ok(Record::TeamQueueCancel {
                        workspace_revision,
                        key: binding.key,
                    })
                },
                true,
            )
            .unwrap();
        assert_eq!(cancel.revision, 13);
        assert!(cancel.intent.is_none());
        let desk = &store.state.desks[&wid(1)];
        assert_eq!(
            desk.workspace.get(binding.key).unwrap().phase,
            RunPhase::Closed
        );
        assert_eq!(
            desk.project_runs.get(&binding.key.run).map(|p| p.mode),
            Some(write.mode)
        );
        let final_state = store.state.clone();
        let final_head = store.head;
        drop(store);
        let store = scratch.store();
        assert_eq!(store.state, final_state);
        assert_eq!(store.head, final_head);
        assert_eq!(
            fs::read(root.join(PRE_PROJECT_TOOL_V5_BACKUP)).unwrap(),
            bytes
        );
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_project_steps_replay_exact_arm_call_and_admission_without_intent() {
        use pixh_provider::project_tool::Tool;
        use pixh_tool_broker::project_protocol::OutputBody;
        private_project_steps_fixture(
            Tool::ReadText,
            OutputBody::Text {
                bytes: 5,
                text: "hello".into(),
            },
            None,
            true,
        );
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_project_directory_result_and_disclosure_replay_without_intent() {
        use pixh_provider::project_tool::Tool;
        use pixh_tool_broker::project_protocol::{DirectoryEntry, EntryKind, OutputBody};
        private_project_steps_fixture(
            Tool::ListDirectory,
            OutputBody::Directory {
                entries: vec![
                    DirectoryEntry {
                        name: "a".into(),
                        kind: EntryKind::Directory,
                        bytes: None,
                    },
                    DirectoryEntry {
                        name: "b.txt".into(),
                        kind: EntryKind::File,
                        bytes: Some(5),
                    },
                ],
                excluded: 1,
            },
            Some(pixh_tool_broker::project_protocol::CloseReason::ContinuationNotAttempted),
            false,
        );
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_project_stage_specific_closure_remains_remote_unknown() {
        use pixh_provider::project_tool::Tool;
        use pixh_tool_broker::project_protocol::{CloseReason, OutputBody};
        for reason in [
            CloseReason::DeniedBeforeAdmission,
            CloseReason::LocalNotAttempted,
            CloseReason::LocalOutcomeUnknown,
            CloseReason::DisclosureDenied,
            CloseReason::ContinuationOutcomeUnknown,
        ] {
            private_project_steps_fixture(
                Tool::ReadText,
                OutputBody::Text {
                    bytes: 5,
                    text: "hello".into(),
                },
                Some(reason),
                false,
            );
        }
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_project_rejected_review_never_unblocks_dependent_task() {
        use pixh_provider::project_tool::Tool;
        use pixh_tool_broker::project_protocol::OutputBody;
        private_project_steps_fixture(
            Tool::ReadText,
            OutputBody::Text {
                bytes: 5,
                text: "hello".into(),
            },
            None,
            false,
        );
    }

    #[cfg(feature = "project-tool-product")]
    fn private_project_steps_fixture(
        tool: pixh_provider::project_tool::Tool,
        output: pixh_tool_broker::project_protocol::OutputBody,
        terminal_close: Option<pixh_tool_broker::project_protocol::CloseReason>,
        review_accept: bool,
    ) {
        use pixh_provider::project_tool::{ParsedCall, Tool, continuation_context_digest};
        use pixh_tool_broker::project_protocol::{
            Admission, BodyRef, CloseReason, Disclosure, Header, Origin, OutputBody, Stage,
            TurnIdentity,
        };
        use project_steps::Write;
        let scratch = Scratch::new();
        let (mut store, old_binding, queue) = private_project_queue_fixture(&scratch);
        let binding = queue.queue.binding.clone();
        store
            .enable_catalog_schema(11, OpenMode::ProjectToolProduct)
            .unwrap();
        let receipt = store
            .execute(
                Some(rid(90)),
                11,
                |_| Ok(Record::ProjectTeamQueue(queue.clone())),
                true,
            )
            .unwrap();
        assert_eq!(receipt.revision, 12);
        assert!(receipt.intent.is_none());
        let desk = &store.state.desks[&wid(1)];
        let arm = team_dispatch::ArmRecord {
            key: binding.key,
            task: binding.task.task,
            approval_revision: 12,
            workspace_revision: desk.workspace.revision(),
            selection_sha256: binding.selection.digest(),
            request_sha256: binding.request_sha256,
        };
        let mut wrong_mode = queue.mode;
        wrong_mode.grant.grant_id += 1;
        assert!(matches!(
            store.state.propose(
                rid(91),
                &Record::ProjectStep(Write::Arm(project_steps::ArmRecord {
                    arm,
                    mode: wrong_mode
                }))
            ),
            Err(StoreError::InvalidInput)
        ));
        assert!(matches!(
            store.state.propose(rid(91), &Record::TeamArm(arm)),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let arm = Record::ProjectStep(Write::Arm(project_steps::ArmRecord {
            arm,
            mode: queue.mode,
        }));
        let raw_arm = encode_record(&arm);
        assert_eq!(&raw_arm[..2], &[31, 12]);
        assert_eq!(
            decode_record(
                &raw_arm,
                &store.state,
                &store.conn,
                rid(91),
                PRODUCT_TOOL_VERSION
            )
            .unwrap(),
            arm
        );
        for end in 0..raw_arm.len() {
            assert!(
                decode_record(
                    &raw_arm[..end],
                    &store.state,
                    &store.conn,
                    rid(91),
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
        }
        for version in [VERSION, BODY_VERSION, TEAM_VERSION, TEAM_QUEUE_VERSION, 6] {
            assert!(decode_record(&raw_arm, &store.state, &store.conn, rid(91), version).is_err());
        }
        let raw_args = r#"{ "components" : ["docs","example.txt"] }"#;
        let parsed =
            ParsedCall::from_complete_fields("fixture-call".into(), tool.name(), raw_args.into())
                .unwrap();
        let pending_header = Header {
            expected_revision: 12,
            turn: TurnIdentity {
                key: binding.key,
                fence: pixh_core::DispatchFence::from_persisted(1).unwrap(),
                origin: Origin::Team {
                    task: binding.task.task.get(),
                    member: binding.task.member.get(),
                    binding_revision: queue.mode.member_binding_revision,
                },
                profile_id: binding.selection.profile_id,
                profile_revision: binding.selection.profile_revision,
                selection_sha256: binding.selection.digest(),
                initial_request_sha256: binding.request_sha256,
            },
        };
        let requested_before_arm = Record::ProjectStep(Write::Requested(
            project_steps::RequestRecord::from_call(pending_header, &parsed).unwrap(),
        ));
        assert!(store.state.propose(rid(92), &requested_before_arm).is_err());
        let receipt = store
            .execute(Some(rid(91)), 12, |_| Ok(arm.clone()), true)
            .unwrap();
        assert_eq!(receipt.revision, 13);
        assert!(receipt.intent.is_none());
        let desk = &store.state.desks[&wid(1)];
        let run = desk.workspace.get(binding.key).unwrap();
        assert_eq!(run.phase, RunPhase::DispatchUncertain);
        assert!(run.result_id.is_none() && !run.cancel_requested);
        let prior = &desk.project_runs[&binding.key.run];
        assert_eq!(prior.armed_revision, Some(13));
        assert_eq!(prior.ledger.stage(), Stage::Empty);
        let header = Header {
            expected_revision: 13,
            turn: TurnIdentity {
                fence: run.fence.unwrap(),
                ..pending_header.turn
            },
        };
        let mut old_header = header;
        old_header.turn.key = old_binding.key;
        let foreign = Record::ProjectStep(Write::Requested(
            project_steps::RequestRecord::from_call(old_header, &parsed).unwrap(),
        ));
        assert!(store.state.propose(rid(92), &foreign).is_err());
        let mut wrong_fence = header;
        wrong_fence.turn.fence =
            pixh_core::DispatchFence::from_persisted(header.turn.fence.get() + 1).unwrap();
        let foreign = Record::ProjectStep(Write::Requested(
            project_steps::RequestRecord::from_call(wrong_fence, &parsed).unwrap(),
        ));
        assert!(store.state.propose(rid(92), &foreign).is_err());
        let mut premature = Admission {
            header,
            call_sha256: parsed.request_sha256(),
            grant: queue.mode.grant,
            review_sha256: [0; 32],
        };
        premature.review_sha256 = premature.expected_review_sha256();
        assert!(
            store
                .state
                .propose(rid(93), &Record::ProjectStep(Write::Admit(premature)))
                .is_err()
        );
        let requested = Record::ProjectStep(Write::Requested(
            project_steps::RequestRecord::from_call(header, &parsed).unwrap(),
        ));
        let raw = encode_record(&requested);
        let bytes = requested.body_bytes().unwrap().to_vec();
        assert_eq!(raw[0], 24);
        assert!(
            decode_record(
                &raw,
                &store.state,
                &store.conn,
                rid(92),
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        let before = store.state.clone();
        let head = store.head;
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let staged = plan_tx(
                &tx,
                &store.state,
                store.head,
                Some(rid(92)),
                13,
                |_| Ok(requested.clone()),
                true,
            )
            .unwrap();
            assert!(matches!(staged, Plan::New(_)));
            assert_eq!(
                decode_record(&raw, &store.state, &tx, rid(92), PRODUCT_TOOL_VERSION).unwrap(),
                requested
            );
            tx.rollback().unwrap();
        }
        let (rolled, rolled_head) = reconstruct(&store.conn).unwrap();
        assert_eq!(rolled, before);
        assert_eq!(rolled_head, head);
        assert!(transcript::read_body(&store.conn, rid(92), bytes.len() as u64).is_err());
        let receipt = store
            .execute(Some(rid(92)), 13, |_| Ok(requested.clone()), true)
            .unwrap();
        assert_eq!(receipt.revision, 14);
        assert!(receipt.intent.is_none());
        assert_eq!(
            transcript::read_body(&store.conn, rid(92), bytes.len() as u64).unwrap(),
            bytes
        );
        assert_eq!(
            decode_record(
                &raw,
                &store.state,
                &store.conn,
                rid(92),
                PRODUCT_TOOL_VERSION
            )
            .unwrap(),
            requested
        );
        for end in 0..raw.len() {
            assert!(
                decode_record(
                    &raw[..end],
                    &store.state,
                    &store.conn,
                    rid(92),
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
        }
        let mut extra = raw.clone();
        extra.push(0);
        assert!(
            decode_record(
                &extra,
                &store.state,
                &store.conn,
                rid(92),
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        let mut unknown_origin = raw.clone();
        unknown_origin[41] = 2;
        assert!(
            decode_record(
                &unknown_origin,
                &store.state,
                &store.conn,
                rid(92),
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        for version in [VERSION, BODY_VERSION, TEAM_VERSION, TEAM_QUEUE_VERSION, 6] {
            assert!(decode_record(&raw, &store.state, &store.conn, rid(92), version).is_err());
        }
        // Each forged body rebinds length and SHA, but cannot rebind actual
        // raw wire grammar, duplicate members, or canonical representation.
        let bad_bodies = [
            br#"{"id":"a","id":"b","tool":"pixh_project_read_text","rawArguments":"{}"}"#.to_vec(),
            br#"{"id":"fixture-call","tool":"pixh_project_read_text","rawArguments":"{}","extra":true}"#.to_vec(),
            br#"{"id":"fixture-call","tool":"pixh_project_read_text","rawArguments":"{\"components\":[\"other.txt\"]}"}"#.to_vec(),
            {
                let mut changed=bytes.clone(); changed.push(b' '); changed
            },
        ];
        for body in bad_bodies {
            let mut rebound = raw.clone();
            let offset = rebound.len() - 36;
            rebound[offset..offset + 4].copy_from_slice(&(body.len() as u32).to_le_bytes());
            rebound[offset + 4..].copy_from_slice(&Sha256::digest(&body));
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            tx.execute(
                "UPDATE transcript_body SET body=?1 WHERE request_id='92'",
                [&body],
            )
            .unwrap();
            assert!(
                decode_record(&rebound, &store.state, &tx, rid(92), PRODUCT_TOOL_VERSION).is_err()
            );
            tx.rollback().unwrap();
        }
        let prior = &store.state.desks[&wid(1)].project_runs[&binding.key.run];
        assert_eq!(prior.ledger.stage(), Stage::Requested);
        assert_eq!(prior.ledger.call().unwrap().raw_arguments, raw_args);
        assert!(prior.ledger.admission().is_none());
        let duplicate_new = Record::ProjectStep(Write::Requested(
            project_steps::RequestRecord::from_call(
                Header {
                    expected_revision: 14,
                    ..header
                },
                &parsed,
            )
            .unwrap(),
        ));
        assert!(store.state.propose(rid(93), &duplicate_new).is_err());
        let replay_request = store
            .execute(Some(rid(92)), 13, |_| Ok(requested.clone()), true)
            .unwrap();
        assert_eq!(replay_request.disposition, Disposition::AlreadyCommitted);
        assert!(replay_request.intent.is_none());
        if terminal_close == Some(CloseReason::DeniedBeforeAdmission) {
            private_project_terminal_fixture(
                store,
                &scratch,
                &binding,
                header,
                terminal_close,
                None,
                review_accept,
            );
            return;
        }
        let mut admit = Admission {
            header: Header {
                expected_revision: 14,
                ..header
            },
            call_sha256: parsed.request_sha256(),
            grant: queue.mode.grant,
            review_sha256: [0; 32],
        };
        admit.review_sha256 = admit.expected_review_sha256();
        let mut wrong_grant = admit;
        wrong_grant.grant.grant_id += 1;
        wrong_grant.review_sha256 = wrong_grant.expected_review_sha256();
        let mut wrong_call = admit;
        wrong_call.call_sha256 = [8; 32];
        wrong_call.review_sha256 = wrong_call.expected_review_sha256();
        let mut wrong_scope = admit;
        wrong_scope.header.turn.profile_id += 1;
        wrong_scope.review_sha256 = wrong_scope.expected_review_sha256();
        let mut stale = admit;
        stale.header.expected_revision -= 1;
        stale.review_sha256 = stale.expected_review_sha256();
        let mut wrong_grant_scope = admit;
        wrong_grant_scope.grant.scope_sha256 = [6; 32];
        wrong_grant_scope.review_sha256 = wrong_grant_scope.expected_review_sha256();
        let mut wrong_binding = admit;
        wrong_binding.header.turn.origin = Origin::Team {
            task: binding.task.task.get(),
            member: binding.task.member.get(),
            binding_revision: queue.mode.member_binding_revision - 1,
        };
        wrong_binding.review_sha256 = wrong_binding.expected_review_sha256();
        for invalid in [
            wrong_grant,
            wrong_grant_scope,
            wrong_call,
            wrong_scope,
            wrong_binding,
            stale,
        ] {
            let record = Record::ProjectStep(Write::Admit(invalid));
            assert!(store.state.propose(rid(93), &record).is_err());
        }
        let admission = Record::ProjectStep(Write::Admit(admit));
        let raw_admit = encode_record(&admission);
        assert_eq!(raw_admit[0], 25);
        assert!(admission.body_bytes().is_none());
        assert_eq!(
            decode_record(
                &raw_admit,
                &store.state,
                &store.conn,
                rid(93),
                PRODUCT_TOOL_VERSION
            )
            .unwrap(),
            admission
        );
        for end in 0..raw_admit.len() {
            assert!(
                decode_record(
                    &raw_admit[..end],
                    &store.state,
                    &store.conn,
                    rid(93),
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
        }
        for version in [VERSION, BODY_VERSION, TEAM_VERSION, TEAM_QUEUE_VERSION, 6] {
            assert!(
                decode_record(&raw_admit, &store.state, &store.conn, rid(93), version).is_err()
            );
        }
        let receipt = store
            .execute(Some(rid(93)), 14, |_| Ok(admission.clone()), true)
            .unwrap();
        assert_eq!(receipt.revision, 15);
        assert!(receipt.intent.is_none());
        let prior = &store.state.desks[&wid(1)].project_runs[&binding.key.run];
        assert_eq!(prior.ledger.stage(), Stage::Admitted);
        assert!(prior.ledger.admission() == Some(admit));
        assert!(prior.ledger.output().is_none());
        let mut duplicate = admit;
        duplicate.header.expected_revision = 15;
        duplicate.review_sha256 = duplicate.expected_review_sha256();
        assert!(
            store
                .state
                .propose(rid(94), &Record::ProjectStep(Write::Admit(duplicate)))
                .is_err()
        );
        let desk = &store.state.desks[&wid(1)];
        let run = desk.workspace.get(binding.key).unwrap();
        assert_eq!(run.phase, RunPhase::DispatchUncertain);
        assert!(run.result_id.is_none());
        assert_eq!(desk.transcript.len(), 1);
        let body_count: i64 = store
            .conn
            .query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body_count, 2); // one old transcript body + one private call body
        let target = team_dispatch::FencedTarget::from_binding(&binding, run.fence.unwrap());
        let settlement = Record::TeamSettlement(team_dispatch::Settlement::End {
            target,
            reason: ModelEndReason::RemoteOutcomeUnknown,
        });
        assert!(matches!(
            store.state.propose(rid(94), &settlement),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let final_state = store.state.clone();
        let final_head = store.head;
        drop(store);
        let mut store = scratch.store();
        assert_eq!(store.state, final_state);
        assert_eq!(store.head, final_head);
        for (id, expected, record) in [(91, 12, arm), (92, 13, requested), (93, 14, admission)] {
            let replay = store
                .execute(Some(rid(id)), expected, |_| Ok(record), true)
                .unwrap();
            assert_eq!(replay.disposition, Disposition::AlreadyCommitted);
            assert!(replay.intent.is_none());
        }
        assert_eq!(store.head, final_head);

        if matches!(
            terminal_close,
            Some(CloseReason::LocalNotAttempted | CloseReason::LocalOutcomeUnknown)
        ) {
            private_project_terminal_fixture(
                store,
                &scratch,
                &binding,
                header,
                terminal_close,
                None,
                review_accept,
            );
            return;
        }
        let header = Header {
            expected_revision: 15,
            ..header
        };
        let (canonical, output_ref) = output.encode(tool).unwrap();
        let mut disclosure = Disclosure {
            header,
            admission_sha256: admit.admission_sha256(),
            output: output_ref,
            continuation_context_sha256: continuation_context_digest(
                binding.selection.context_sha256,
                binding.request_sha256,
                parsed.request_sha256(),
                output_ref.sha256,
            ),
            // Historical fixture assertion only; real exact continuation
            // request bytes and native approval are not present in this slice.
            continuation_request_sha256: [12; 32],
            review_sha256: [0; 32],
        };
        disclosure.review_sha256 = disclosure.expected_review_sha256();
        assert!(
            store
                .state
                .propose(
                    rid(95),
                    &Record::ProjectStep(Write::DisclosureArm(disclosure))
                )
                .is_err()
        );
        let wrong_tool = match tool {
            Tool::ReadText => Tool::ListDirectory,
            Tool::ListDirectory => Tool::ReadText,
        };
        let wrong_output = match wrong_tool {
            Tool::ReadText => OutputBody::Text {
                bytes: 0,
                text: String::new(),
            },
            Tool::ListDirectory => OutputBody::Directory {
                entries: vec![],
                excluded: 0,
            },
        };
        let wrong = Record::ProjectStep(Write::LocalResult(
            project_steps::ResultRecord::from_output(
                header,
                admit.admission_sha256(),
                wrong_tool,
                &wrong_output,
            )
            .unwrap(),
        ));
        assert!(store.state.propose(rid(94), &wrong).is_err());
        let wrong = Record::ProjectStep(Write::LocalResult(
            project_steps::ResultRecord::from_output(header, [99; 32], tool, &output).unwrap(),
        ));
        assert!(store.state.propose(rid(94), &wrong).is_err());
        let result = Record::ProjectStep(Write::LocalResult(
            project_steps::ResultRecord::from_output(
                header,
                admit.admission_sha256(),
                tool,
                &output,
            )
            .unwrap(),
        ));
        let raw_result = encode_record(&result);
        assert_eq!(raw_result[0], 26);
        assert_eq!(result.body_bytes(), Some(canonical.as_slice()));
        assert!(
            decode_record(
                &raw_result,
                &store.state,
                &store.conn,
                rid(94),
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        let before = store.state.clone();
        let head = store.head;
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let staged = plan_tx(
                &tx,
                &store.state,
                store.head,
                Some(rid(94)),
                15,
                |_| Ok(result.clone()),
                true,
            )
            .unwrap();
            assert!(matches!(staged, Plan::New(_)));
            assert_eq!(
                decode_record(
                    &raw_result,
                    &store.state,
                    &tx,
                    rid(94),
                    PRODUCT_TOOL_VERSION
                )
                .unwrap(),
                result
            );
            tx.rollback().unwrap();
        }
        let (rolled, rolled_head) = reconstruct(&store.conn).unwrap();
        assert_eq!(rolled, before);
        assert_eq!(rolled_head, head);
        assert!(transcript::read_body(&store.conn, rid(94), canonical.len() as u64).is_err());
        let receipt = store
            .execute(Some(rid(94)), 15, |_| Ok(result.clone()), true)
            .unwrap();
        assert_eq!(receipt.revision, 16);
        assert!(receipt.intent.is_none());
        let prior = &store.state.desks[&wid(1)].project_runs[&binding.key.run];
        assert_eq!(prior.ledger.stage(), Stage::LocalReady);
        assert_eq!(prior.ledger.output(), Some(output_ref));
        assert_eq!(prior.local_result_request, Some(rid(94)));
        assert_eq!(
            transcript::read_body(
                &store.conn,
                prior.local_result_request.unwrap(),
                u64::from(output_ref.bytes)
            )
            .unwrap(),
            canonical
        );
        assert_eq!(
            decode_record(
                &raw_result,
                &store.state,
                &store.conn,
                rid(94),
                PRODUCT_TOOL_VERSION
            )
            .unwrap(),
            result
        );
        for end in 0..raw_result.len() {
            assert!(
                decode_record(
                    &raw_result[..end],
                    &store.state,
                    &store.conn,
                    rid(94),
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
        }
        let mut extra = raw_result.clone();
        extra.push(0);
        assert!(
            decode_record(
                &extra,
                &store.state,
                &store.conn,
                rid(94),
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        for version in [VERSION, BODY_VERSION, TEAM_VERSION, TEAM_QUEUE_VERSION, 6] {
            assert!(
                decode_record(&raw_result, &store.state, &store.conn, rid(94), version).is_err()
            );
        }
        // Real body lookup is by the exact journal request. Even a valid
        // other body or an orphan/missing ID does not satisfy this reference.
        assert!(
            decode_record(
                &raw_result,
                &store.state,
                &store.conn,
                rid(92),
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        let bad_bodies=[
            br#"{"bytes":5,"kind":"text","text":"hello","text":"other"}"#.to_vec(),
            br#"{"bytes":7,"kind":"text","text":"hello"}"#.to_vec(),
            br#"{"entries":[{"bytes":null,"kind":"directory","name":"../escape"}],"excluded":0,"kind":"directory"}"#.to_vec(),
            {let mut changed=canonical.clone();changed.push(b' ');changed},
        ];
        for body in bad_bodies {
            let mut rebound = raw_result.clone();
            let offset = rebound.len() - 36;
            rebound[offset..offset + 4].copy_from_slice(&(body.len() as u32).to_le_bytes());
            rebound[offset + 4..].copy_from_slice(&Sha256::digest(&body));
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            tx.execute(
                "UPDATE transcript_body SET body=?1 WHERE request_id='94'",
                [&body],
            )
            .unwrap();
            assert!(
                decode_record(&rebound, &store.state, &tx, rid(94), PRODUCT_TOOL_VERSION).is_err()
            );
            tx.rollback().unwrap();
        }
        {
            let mut altered = canonical.clone();
            altered[0] = b'[';
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            tx.execute(
                "UPDATE transcript_body SET body=?1 WHERE request_id='94'",
                [&altered],
            )
            .unwrap();
            assert!(
                decode_record(
                    &raw_result,
                    &store.state,
                    &tx,
                    rid(94),
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
            tx.rollback().unwrap();
        }
        let duplicate = Record::ProjectStep(Write::LocalResult(
            project_steps::ResultRecord::from_output(
                Header {
                    expected_revision: 16,
                    ..header
                },
                admit.admission_sha256(),
                tool,
                &output,
            )
            .unwrap(),
        ));
        assert!(store.state.propose(rid(95), &duplicate).is_err());
        if terminal_close == Some(CloseReason::DisclosureDenied) {
            private_project_terminal_fixture(
                store,
                &scratch,
                &binding,
                header,
                terminal_close,
                None,
                review_accept,
            );
            return;
        }
        disclosure.header.expected_revision = 16;
        disclosure.review_sha256 = disclosure.expected_review_sha256();
        let mut wrong_context = disclosure;
        wrong_context.continuation_context_sha256 = [13; 32];
        wrong_context.review_sha256 = wrong_context.expected_review_sha256();
        let mut wrong_body = disclosure;
        wrong_body.output = BodyRef::from_bytes(b"other").unwrap();
        wrong_body.review_sha256 = wrong_body.expected_review_sha256();
        let mut wrong_admission = disclosure;
        wrong_admission.admission_sha256 = [14; 32];
        wrong_admission.review_sha256 = wrong_admission.expected_review_sha256();
        let mut wrong_initial = disclosure;
        wrong_initial.continuation_request_sha256 = binding.request_sha256;
        wrong_initial.review_sha256 = wrong_initial.expected_review_sha256();
        let mut wrong_review = disclosure;
        wrong_review.review_sha256 = [15; 32];
        let mut wrong_scope = disclosure;
        wrong_scope.header.turn.profile_revision += 1;
        wrong_scope.review_sha256 = wrong_scope.expected_review_sha256();
        for wrong in [
            wrong_context,
            wrong_body,
            wrong_admission,
            wrong_initial,
            wrong_review,
            wrong_scope,
        ] {
            assert!(
                store
                    .state
                    .propose(rid(95), &Record::ProjectStep(Write::DisclosureArm(wrong)))
                    .is_err()
            );
        }
        let disclosure_record = Record::ProjectStep(Write::DisclosureArm(disclosure));
        let raw_disclosure = encode_record(&disclosure_record);
        assert_eq!(raw_disclosure[0], 27);
        assert!(disclosure_record.body_bytes().is_none());
        assert_eq!(
            decode_record(
                &raw_disclosure,
                &store.state,
                &store.conn,
                rid(95),
                PRODUCT_TOOL_VERSION
            )
            .unwrap(),
            disclosure_record
        );
        for end in 0..raw_disclosure.len() {
            assert!(
                decode_record(
                    &raw_disclosure[..end],
                    &store.state,
                    &store.conn,
                    rid(95),
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
        }
        for version in [VERSION, BODY_VERSION, TEAM_VERSION, TEAM_QUEUE_VERSION, 6] {
            assert!(
                decode_record(&raw_disclosure, &store.state, &store.conn, rid(95), version)
                    .is_err()
            );
        }
        let mut unimplemented = raw_disclosure.clone();
        unimplemented[0] = 34;
        assert!(
            decode_record(
                &unimplemented,
                &store.state,
                &store.conn,
                rid(95),
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        let receipt = store
            .execute(Some(rid(95)), 16, |_| Ok(disclosure_record.clone()), true)
            .unwrap();
        assert_eq!(receipt.revision, 17);
        assert!(receipt.intent.is_none());
        let desk = &store.state.desks[&wid(1)];
        let prior = &desk.project_runs[&binding.key.run];
        assert_eq!(prior.ledger.stage(), Stage::DisclosureArmed);
        assert!(prior.ledger.disclosure() == Some(disclosure));
        assert_eq!(prior.local_result_request, Some(rid(94)));
        assert!(prior.ledger.terminal().is_none());
        assert_eq!(desk.transcript.len(), 1);
        let run = desk.workspace.get(binding.key).unwrap();
        assert_eq!(run.phase, RunPhase::DispatchUncertain);
        assert!(run.result_id.is_none());
        let body_count: i64 = store
            .conn
            .query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body_count, 3); // old transcript + raw call + local result, no disclosure body
        assert!(store.state.propose(rid(96), &settlement).is_err());
        let mut duplicate = disclosure;
        duplicate.header.expected_revision = 17;
        duplicate.review_sha256 = duplicate.expected_review_sha256();
        assert!(
            store
                .state
                .propose(
                    rid(96),
                    &Record::ProjectStep(Write::DisclosureArm(duplicate))
                )
                .is_err()
        );
        let final_state = store.state.clone();
        let final_head = store.head;
        drop(store);
        let mut store = scratch.store();
        assert_eq!(store.state, final_state);
        assert_eq!(store.head, final_head);
        for (id, expected, record) in [(94, 15, result), (95, 16, disclosure_record)] {
            let replay = store
                .execute(Some(rid(id)), expected, |_| Ok(record), true)
                .unwrap();
            assert_eq!(replay.disposition, Disposition::AlreadyCommitted);
            assert!(replay.intent.is_none());
        }
        assert_eq!(store.head, final_head);
        private_project_terminal_fixture(
            store,
            &scratch,
            &binding,
            header,
            terminal_close,
            Some(disclosure),
            review_accept,
        );
    }

    #[cfg(feature = "project-tool-product")]
    fn private_project_terminal_fixture(
        mut store: CatalogStore,
        scratch: &Scratch,
        binding: &team_dispatch::Binding,
        header: pixh_tool_broker::project_protocol::Header,
        close: Option<pixh_tool_broker::project_protocol::CloseReason>,
        disclosure: Option<pixh_tool_broker::project_protocol::Disclosure>,
        review_accept: bool,
    ) {
        use pixh_tool_broker::project_protocol::{
            BodyRef, Close, CloseReason, Header, Stage, Terminal,
        };
        use project_steps::Write;
        let expected = store.state.revision;
        let header = Header {
            expected_revision: expected,
            ..header
        };
        let request = rid(96);
        let text = "Synthetic fixture-only final task result 🙂";
        let desk = &store.state.desks[&binding.key.workspace];
        let prior = &desk.project_runs[&binding.key.run];
        let wrong_stage = if prior.ledger.stage() == Stage::Requested {
            CloseReason::ContinuationOutcomeUnknown
        } else {
            CloseReason::DeniedBeforeAdmission
        };
        assert!(
            store
                .state
                .propose(
                    request,
                    &Record::ProjectStep(Write::Close(Close {
                        header,
                        reason: wrong_stage
                    }))
                )
                .is_err()
        );
        for reason in [
            CloseReason::CancelledBeforeAdmission,
            CloseReason::GrantRevokedBeforeDisclosure,
            CloseReason::PriorUnknown,
            CloseReason::ObservedStopUnknown,
        ] {
            let wrong = Record::ProjectStep(Write::Close(Close { header, reason }));
            assert!(matches!(
                store.state.propose(request, &wrong),
                Err(StoreError::CapabilitiesDisabled)
            ));
            assert!(
                decode_record(
                    &encode_record(&wrong),
                    &store.state,
                    &store.conn,
                    request,
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
        }
        let final_body = BodyRef::from_bytes(text.as_bytes()).unwrap();
        let premature = Record::ProjectStep(Write::Review(project_steps::ReviewRecord {
            header,
            result: pixh_core::ResultId::new(request.get()).unwrap(),
            final_body,
            disclosure_sha256: disclosure.map_or([1; 32], |d| d.disclosure_sha256()),
            accept: review_accept,
        }));
        assert!(store.state.propose(rid(97), &premature).is_err());
        let terminal = match close {
            Some(reason) => {
                assert!(
                    disclosure.is_some()
                        || !matches!(
                            reason,
                            CloseReason::ContinuationNotAttempted
                                | CloseReason::ContinuationOutcomeUnknown
                        )
                );
                Record::ProjectStep(Write::Close(Close { header, reason }))
            }
            None => {
                let disclosure = disclosure.expect("fixture disclosure");
                for invalid in ["", "  ", "bad\0body"] {
                    assert!(
                        project_steps::FinishRecord::from_text(
                            header,
                            disclosure.disclosure_sha256(),
                            invalid
                        )
                        .is_err()
                    );
                }
                assert!(
                    project_steps::FinishRecord::from_text(
                        header,
                        disclosure.disclosure_sha256(),
                        &"x".repeat(MAX_REPLY_BODY_BYTES + 1)
                    )
                    .is_err()
                );
                let wrong = Record::ProjectStep(Write::Finish(
                    project_steps::FinishRecord::from_text(header, [99; 32], text).unwrap(),
                ));
                assert!(store.state.propose(request, &wrong).is_err());
                Record::ProjectStep(Write::Finish(
                    project_steps::FinishRecord::from_text(
                        header,
                        disclosure.disclosure_sha256(),
                        text,
                    )
                    .unwrap(),
                ))
            }
        };
        let mut wrong_header = header;
        wrong_header.turn.fence =
            pixh_core::DispatchFence::from_persisted(header.turn.fence.get() + 1).unwrap();
        let wrong = match close {
            Some(reason) => Record::ProjectStep(Write::Close(Close {
                header: wrong_header,
                reason,
            })),
            None => Record::ProjectStep(Write::Finish(
                project_steps::FinishRecord::from_text(
                    wrong_header,
                    disclosure.unwrap().disclosure_sha256(),
                    text,
                )
                .unwrap(),
            )),
        };
        assert!(store.state.propose(request, &wrong).is_err());
        let wrong_header = Header {
            expected_revision: expected - 1,
            ..header
        };
        let stale = match close {
            Some(reason) => Record::ProjectStep(Write::Close(Close {
                header: wrong_header,
                reason,
            })),
            None => Record::ProjectStep(Write::Finish(
                project_steps::FinishRecord::from_text(
                    wrong_header,
                    disclosure.unwrap().disclosure_sha256(),
                    text,
                )
                .unwrap(),
            )),
        };
        assert!(store.state.propose(request, &stale).is_err());
        let payload = encode_record(&terminal);
        assert_eq!(payload[0], if close.is_some() { 29 } else { 28 });
        assert_eq!(
            terminal.body_bytes(),
            if close.is_some() {
                None
            } else {
                Some(text.as_bytes())
            }
        );
        for version in [VERSION, BODY_VERSION, TEAM_VERSION, TEAM_QUEUE_VERSION, 6] {
            assert!(decode_record(&payload, &store.state, &store.conn, request, version).is_err());
        }
        let prior_state = store.state.clone();
        let prior_head = store.head;
        let count_before: i64 = store
            .conn
            .query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))
            .unwrap();
        if close.is_none() {
            assert!(
                decode_record(
                    &payload,
                    &store.state,
                    &store.conn,
                    request,
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
        } else {
            assert_eq!(
                decode_record(
                    &payload,
                    &store.state,
                    &store.conn,
                    request,
                    PRODUCT_TOOL_VERSION
                )
                .unwrap(),
                terminal
            );
            for reason_code in [0, 2, 6, 9, 255] {
                let mut invalid = payload.clone();
                *invalid.last_mut().unwrap() = reason_code;
                assert!(
                    decode_record(
                        &invalid,
                        &store.state,
                        &store.conn,
                        request,
                        PRODUCT_TOOL_VERSION
                    )
                    .is_err()
                );
            }
        }
        let assert_terminal = |state: &Catalog| {
            let desk = &state.desks[&binding.key.workspace];
            let prior = &desk.project_runs[&binding.key.run];
            let read = desk
                .team_runs
                .read_execution(&desk.workspace, state.revision, binding.task.task)
                .unwrap()
                .unwrap();
            assert_eq!(prior.ledger.stage(), Stage::Terminal);
            assert_eq!(read.run.phase, RunPhase::Closed);
            assert_eq!(read.run.closed_by, Some(pixh_core::ClosedBy::ConfirmedExit));
            assert_eq!(read.run.fence, Some(header.turn.fence));
            assert_eq!(read.run.review, pixh_core::Review::Unreviewed);
            assert_eq!(desk.transcript.len(), 1);
            if let Some(reason) = close {
                assert_eq!(prior.ledger.terminal(), Some(Terminal::Closed(reason)));
                assert_eq!(read.termination, Some(ModelEndReason::RemoteOutcomeUnknown));
                assert!(read.result.is_none() && read.run.result_id.is_none());
            } else {
                assert_eq!(
                    prior.ledger.terminal(),
                    Some(Terminal::Completed(final_body))
                );
                let id = pixh_core::ResultId::new(request.get()).unwrap();
                assert_eq!(read.run.result_id, Some(id));
                assert!(read.termination.is_none());
                let result = read.result.unwrap();
                assert_eq!(result.id, id);
                assert_eq!(result.body, text);
            }
        };
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let staged = plan_tx(
                &tx,
                &store.state,
                store.head,
                Some(request),
                expected,
                |_| Ok(terminal.clone()),
                true,
            )
            .unwrap();
            let Plan::New(p) = staged else {
                panic!("new terminal proposal")
            };
            assert_eq!(p.head.revision, expected + 1);
            assert!(p.receipt.intent.is_none());
            assert_terminal(&p.next);
            assert_eq!(
                decode_record(&payload, &store.state, &tx, request, PRODUCT_TOOL_VERSION).unwrap(),
                terminal
            );
            tx.rollback().unwrap();
        }
        let (rolled, rolled_head) = reconstruct(&store.conn).unwrap();
        assert_eq!(rolled, prior_state);
        assert_eq!(rolled_head, prior_head);
        let count_rolled: i64 = store
            .conn
            .query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count_rolled, count_before);
        let receipt = store
            .execute(Some(request), expected, |_| Ok(terminal.clone()), true)
            .unwrap();
        assert_eq!(receipt.revision, expected + 1);
        assert!(receipt.intent.is_none());
        assert_eq!(store.head.entries, prior_head.entries + 1);
        assert_terminal(&store.state);
        let count_after: i64 = store
            .conn
            .query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            count_after,
            count_before + if close.is_none() { 1 } else { 0 }
        );
        assert_eq!(
            decode_record(
                &payload,
                &store.state,
                &store.conn,
                request,
                PRODUCT_TOOL_VERSION
            )
            .unwrap(),
            terminal
        );
        for end in 0..payload.len() {
            assert!(
                decode_record(
                    &payload[..end],
                    &store.state,
                    &store.conn,
                    request,
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
        }
        let mut extra = payload.clone();
        extra.push(0);
        assert!(
            decode_record(
                &extra,
                &store.state,
                &store.conn,
                request,
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        if close.is_none() {
            assert_eq!(
                transcript::read_body(&store.conn, request, u64::from(final_body.bytes)).unwrap(),
                text.as_bytes()
            );
            // Bind each malformed replacement's exact length and hash too,
            // to test strict final text grammar, not just digest mismatch.
            for bad in [vec![0xff], b"   ".to_vec(), b"bad\0body".to_vec()] {
                let mut rebound = payload.clone();
                let offset = rebound.len() - 36;
                rebound[offset..offset + 4].copy_from_slice(&(bad.len() as u32).to_le_bytes());
                rebound[offset + 4..].copy_from_slice(&Sha256::digest(&bad));
                let tx = store
                    .conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap();
                tx.execute(
                    "UPDATE transcript_body SET body=?1 WHERE request_id='96'",
                    [&bad],
                )
                .unwrap();
                assert!(
                    decode_record(&rebound, &store.state, &tx, request, PRODUCT_TOOL_VERSION)
                        .is_err()
                );
                tx.rollback().unwrap();
            }
            {
                let mut tampered = text.as_bytes().to_vec();
                tampered[0] ^= 1;
                let tx = store
                    .conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap();
                tx.execute(
                    "UPDATE transcript_body SET body=?1 WHERE request_id='96'",
                    [&tampered],
                )
                .unwrap();
                assert!(
                    decode_record(&payload, &store.state, &tx, request, PRODUCT_TOOL_VERSION)
                        .is_err()
                );
                tx.rollback().unwrap();
            }
            let target = team_dispatch::FencedTarget::from_binding(binding, header.turn.fence);
            let review = Record::TeamSettlement(team_dispatch::Settlement::Review {
                target,
                result: pixh_core::ResultId::new(request.get()).unwrap(),
                accept: true,
            });
            assert!(matches!(
                store.state.propose(rid(97), &review),
                Err(StoreError::CapabilitiesDisabled)
            ));
        }
        let target = team_dispatch::FencedTarget::from_binding(binding, header.turn.fence);
        let end = Record::TeamSettlement(team_dispatch::Settlement::End {
            target,
            reason: ModelEndReason::NotAttempted,
        });
        assert!(matches!(
            store.state.propose(rid(97), &end),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let terminal_head = store.head;
        let terminal_state = store.state.clone();
        drop(store);
        let mut store = scratch.store();
        assert_eq!(store.state, terminal_state);
        assert_eq!(store.head, terminal_head);
        assert_terminal(&store.state);
        let duplicate = store
            .execute(Some(request), expected, |_| Ok(terminal), true)
            .unwrap();
        assert_eq!(duplicate.disposition, Disposition::AlreadyCommitted);
        assert!(duplicate.intent.is_none());
        let conflict_reason = if close == Some(CloseReason::ContinuationOutcomeUnknown) {
            CloseReason::ContinuationNotAttempted
        } else {
            CloseReason::ContinuationOutcomeUnknown
        };
        let conflict = Record::ProjectStep(Write::Close(Close {
            header,
            reason: conflict_reason,
        }));
        // A genuinely different payload cannot replace an existing terminal.
        assert!(matches!(
            store.execute(Some(request), expected, |_| Ok(conflict), true),
            Err(StoreError::RequestConflict)
        ));
        let repeated = Record::ProjectStep(Write::Close(Close {
            header: Header {
                expected_revision: expected + 1,
                ..header
            },
            reason: conflict_reason,
        }));
        assert!(store.state.propose(rid(97), &repeated).is_err());
        assert_eq!(store.head, terminal_head);
        if close.is_none() {
            private_project_review_fixture(store, scratch, binding, header, review_accept);
        } else {
            let review = Record::ProjectStep(Write::Review(project_steps::ReviewRecord {
                header: Header {
                    expected_revision: store.state.revision,
                    ..header
                },
                result: pixh_core::ResultId::new(request.get()).unwrap(),
                final_body,
                disclosure_sha256: disclosure.map_or([1; 32], |d| d.disclosure_sha256()),
                accept: review_accept,
            }));
            assert!(store.state.propose(rid(97), &review).is_err());
            #[cfg(all(
                feature = "provider-protocol-journal",
                feature = "team-execution-product"
            ))]
            {
                drop(store);
                unified_read_candidate::assert_fixture(
                    scratch.profile(),
                    PRODUCT_TOOL_VERSION,
                    &[23, 29, 31],
                );
            }
        }
    }

    #[cfg(feature = "project-tool-product")]
    fn private_project_review_fixture(
        mut store: CatalogStore,
        scratch: &Scratch,
        binding: &team_dispatch::Binding,
        header: pixh_tool_broker::project_protocol::Header,
        accept: bool,
    ) {
        use pixh_core::{ResultId, Review, ReviewId};
        use pixh_team::{Command as T, TaskKind};
        use pixh_tool_broker::project_protocol::{BodyRef, Header, Terminal};
        use project_steps::{ReviewRecord, Write};
        let scope = binding.task.scope;
        let desk = &store.state.desks[&scope.workspace];
        let prior = &desk.project_runs[&binding.key.run];
        let result = desk
            .team_runs
            .read_execution(&desk.workspace, store.state.revision, binding.task.task)
            .unwrap()
            .unwrap()
            .result
            .unwrap();
        let final_body = BodyRef::from_bytes(result.body.as_bytes()).unwrap();
        let disclosure_sha256 = prior.ledger.disclosure().unwrap().disclosure_sha256();
        assert_eq!(
            prior.ledger.terminal(),
            Some(Terminal::Completed(final_body))
        );
        let historical = ReviewRecord {
            header: Header {
                expected_revision: store.state.revision,
                ..header
            },
            result: result.id,
            final_body,
            disclosure_sha256,
            accept,
        };

        // A real independent task can depend on this result. Only the
        // existing authoritative Accepted review may make that queue
        // proposal viable; no new execution is committed by this fixture.
        let expected = store.state.revision;
        let created = store
            .execute(
                None,
                expected,
                |state| {
                    team::local_record(
                        state,
                        scope,
                        TeamAction::CreateTask {
                            kind: TaskKind::PlannedExecution,
                            title: "Dependent review fixture".into(),
                            description: "No actual execution".into(),
                            dependencies: vec![binding.task.task],
                        },
                    )
                },
                true,
            )
            .unwrap();
        let dependent = pixh_team::TaskId::new(created.revision).unwrap();
        let snapshot = store.state.desks[&scope.workspace]
            .team
            .read(scope, created.revision, created.revision)
            .unwrap();
        let task = &snapshot
            .tasks
            .iter()
            .find(|row| row.task.id == dependent)
            .unwrap()
            .task;
        let assignment_revision = task.assignment_revision;
        store
            .execute(
                None,
                created.revision,
                |state| {
                    team::local_record(
                        state,
                        scope,
                        TeamAction::Change(T::Assign {
                            task: dependent,
                            expected_assignment_revision: assignment_revision,
                            member: Some(binding.task.member),
                        }),
                    )
                },
                true,
            )
            .unwrap();
        let candidate = |state: &Catalog| {
            let snapshot = state.desks[&scope.workspace]
                .team
                .read(scope, state.revision, state.revision)
                .unwrap();
            let task = &snapshot
                .tasks
                .iter()
                .find(|row| row.task.id == dependent)
                .unwrap()
                .task;
            state
                .team_queue_record(
                    state.revision,
                    team_dispatch::TaskExpectation {
                        scope,
                        task: dependent,
                        task_revision: task.modified_revision,
                        assignment_revision: task.assignment_revision,
                        dependency_revision: task.dependency_revision,
                        member: binding.task.member,
                        member_revision: binding.task.member_revision,
                    },
                    binding.selection.clone(),
                    [22; 32],
                )
                .unwrap()
        };
        assert!(
            store
                .state
                .propose(rid(100), &candidate(&store.state))
                .is_err()
        );
        assert!(matches!(
            store
                .state
                .propose(rid(100), &Record::ProjectStep(Write::Review(historical))),
            Err(StoreError::RevisionConflict)
        ));

        // Same global actor CAS, not merely a matching historical run. A
        // different selected workspace refuses even a fresh numeric revision.
        let expected = store.state.revision;
        store
            .execute(
                None,
                expected,
                |_| {
                    Ok(Record::Create {
                        workspace: wid(2),
                        epoch: epoch(3),
                        capacity: 1,
                        title: "Other review scope".into(),
                    })
                },
                true,
            )
            .unwrap();
        let expected = store.state.revision;
        store
            .execute(None, expected, |_| Ok(Record::Select(Some(wid(2)))), true)
            .unwrap();
        let foreign = ReviewRecord {
            header: Header {
                expected_revision: store.state.revision,
                ..header
            },
            ..historical
        };
        assert!(matches!(
            store
                .state
                .propose(rid(100), &Record::ProjectStep(Write::Review(foreign))),
            Err(StoreError::RevisionConflict)
        ));
        let expected = store.state.revision;
        store
            .execute(
                None,
                expected,
                |_| Ok(Record::Select(Some(scope.workspace))),
                true,
            )
            .unwrap();
        let expected = store.state.revision;
        let review = ReviewRecord {
            header: Header {
                expected_revision: expected,
                ..header
            },
            ..historical
        };
        let request = rid(120);
        let unrelated = store.state.local_queue(wid(2), epoch(3)).unwrap();
        let busy = store.state.propose(rid(119), &unrelated).unwrap().next;
        let busy_review = ReviewRecord {
            header: Header {
                expected_revision: busy.revision,
                ..header
            },
            ..review
        };
        assert!(matches!(
            busy.propose(request, &Record::ProjectStep(Write::Review(busy_review))),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let target = team_dispatch::FencedTarget::from_binding(binding, header.turn.fence);
        let generic = Record::TeamSettlement(team_dispatch::Settlement::Review {
            target,
            result: result.id,
            accept,
        });
        assert!(matches!(
            store.state.propose(request, &generic),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let wrong_result = ReviewRecord {
            result: ResultId::new(result.id.get() + 1).unwrap(),
            ..review
        };
        let wrong_body = ReviewRecord {
            final_body: BodyRef::from_bytes(b"different final text").unwrap(),
            ..review
        };
        let wrong_disclosure = ReviewRecord {
            disclosure_sha256: [8; 32],
            ..review
        };
        let mut wrong_fence = review;
        wrong_fence.header.turn.fence =
            pixh_core::DispatchFence::from_persisted(header.turn.fence.get() + 1).unwrap();
        let mut wrong_profile = review;
        wrong_profile.header.turn.profile_revision += 1;
        for wrong in [
            wrong_result,
            wrong_body,
            wrong_disclosure,
            wrong_fence,
            wrong_profile,
        ] {
            assert!(
                store
                    .state
                    .propose(request, &Record::ProjectStep(Write::Review(wrong)))
                    .is_err()
            );
        }
        let record = Record::ProjectStep(Write::Review(review));
        let raw = encode_record(&record);
        assert_eq!(raw[0], 32);
        assert!(record.body_bytes().is_none());
        assert_eq!(
            decode_record(
                &raw,
                &store.state,
                &store.conn,
                request,
                PRODUCT_TOOL_VERSION
            )
            .unwrap(),
            record
        );
        for end in 0..raw.len() {
            assert!(
                decode_record(
                    &raw[..end],
                    &store.state,
                    &store.conn,
                    request,
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
        }
        let mut extra = raw.clone();
        extra.push(0);
        assert!(
            decode_record(
                &extra,
                &store.state,
                &store.conn,
                request,
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        let mut invalid = raw.clone();
        *invalid.last_mut().unwrap() = 2;
        assert!(
            decode_record(
                &invalid,
                &store.state,
                &store.conn,
                request,
                PRODUCT_TOOL_VERSION
            )
            .is_err()
        );
        for version in [VERSION, BODY_VERSION, TEAM_VERSION, TEAM_QUEUE_VERSION, 6] {
            assert!(decode_record(&raw, &store.state, &store.conn, request, version).is_err());
        }

        // Pure fixture model of later profile change. No live provider or
        // grant is needed to review the exact retained historical result.
        let mut changed = store.state.clone();
        let member = changed
            .desks
            .get_mut(&scope.workspace)
            .unwrap()
            .member_profiles
            .get_mut(&binding.task.member)
            .unwrap();
        member.profile.revision += 1;
        member.model = "new-fixture-model".into();
        member.binding_revision = expected;
        member.provider_catalog_revision += 1;
        let proposed = changed.propose(request, &record).unwrap();
        assert!(proposed.intent.is_none());

        let prior_state = store.state.clone();
        let prior_head = store.head;
        let count: i64 = store
            .conn
            .query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))
            .unwrap();
        let expected_review = if accept {
            Review::Accepted(ReviewId::new(request.get()).unwrap())
        } else {
            Review::Rejected(ReviewId::new(request.get()).unwrap())
        };
        let check = |state: &Catalog| {
            let desk = &state.desks[&scope.workspace];
            let read = desk
                .team_runs
                .read_execution(&desk.workspace, state.revision, binding.task.task)
                .unwrap()
                .unwrap();
            assert_eq!(read.run.review, expected_review);
            assert_eq!(read.run.result_id, Some(result.id));
            assert_eq!(read.run.closed_by, Some(pixh_core::ClosedBy::ConfirmedExit));
            assert!(read.termination.is_none());
            assert_eq!(read.result.as_ref(), Some(&result));
            assert_eq!(
                desk.project_runs[&binding.key.run],
                prior_state.desks[&scope.workspace].project_runs[&binding.key.run]
            );
            assert_eq!(desk.transcript.len(), 1);
            // Pure subsequent queue proposal only. Accepted exact result
            // unlocks prerequisites, rejected result remains blocked.
            let next = state.propose(rid(121), &candidate(state));
            assert_eq!(next.is_ok(), accept);
            if let Ok(next) = next {
                assert!(next.intent.is_none());
            }
        };
        {
            let tx = store
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            let staged = plan_tx(
                &tx,
                &store.state,
                store.head,
                Some(request),
                expected,
                |_| Ok(record.clone()),
                true,
            )
            .unwrap();
            let Plan::New(p) = staged else {
                panic!("new review")
            };
            assert!(p.receipt.intent.is_none());
            assert_eq!(p.head.revision, expected + 1);
            check(&p.next);
            tx.rollback().unwrap();
        }
        let (rolled, rolled_head) = reconstruct(&store.conn).unwrap();
        assert_eq!(rolled, prior_state);
        assert_eq!(rolled_head, prior_head);
        let receipt = store
            .execute(Some(request), expected, |_| Ok(record.clone()), true)
            .unwrap();
        assert_eq!(receipt.revision, expected + 1);
        assert!(receipt.intent.is_none());
        assert_eq!(store.head.entries, prior_head.entries + 1);
        check(&store.state);
        assert_eq!(
            store
                .conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            count
        );
        assert_eq!(
            transcript::read_body(
                &store.conn,
                rid(result.id.get()),
                u64::from(final_body.bytes)
            )
            .unwrap(),
            result.body.as_bytes()
        );
        let after = store.state.clone();
        let head = store.head;
        drop(store);
        let mut store = scratch.store();
        assert_eq!(store.state, after);
        assert_eq!(store.head, head);
        check(&store.state);
        let duplicate = store
            .execute(Some(request), expected, |_| Ok(record), true)
            .unwrap();
        assert_eq!(duplicate.disposition, Disposition::AlreadyCommitted);
        assert!(duplicate.intent.is_none());
        let changed = Record::ProjectStep(Write::Review(ReviewRecord {
            accept: !accept,
            ..review
        }));
        assert!(matches!(
            store.execute(Some(request), expected, |_| Ok(changed), true),
            Err(StoreError::RequestConflict)
        ));
        let repeated = Record::ProjectStep(Write::Review(ReviewRecord {
            header: Header {
                expected_revision: expected + 1,
                ..header
            },
            ..review
        }));
        assert!(store.state.propose(rid(121), &repeated).is_err());
        assert_eq!(store.head, head);
        #[cfg(all(
            feature = "provider-protocol-journal",
            feature = "team-execution-product"
        ))]
        {
            drop(store);
            unified_read_candidate::assert_fixture(
                scratch.profile(),
                PRODUCT_TOOL_VERSION,
                &[5, 9, 10, 11, 17, 23, 24, 25, 26, 27, 28, 31, 32],
            );
        }
    }

    #[cfg(feature = "project-tool-product")]
    fn private_project_prior_setup(
        scratch: &Scratch,
        stage: project_prior::PriorStage,
    ) -> (CatalogStore, team_dispatch::Binding) {
        use pixh_provider::project_tool::{ParsedCall, Tool, continuation_context_digest};
        use pixh_tool_broker::project_protocol::{Admission, Disclosure, Header, OutputBody};
        use project_prior::PriorStage;
        use project_steps::Write;
        let (mut store, _, queue) = private_project_queue_fixture(scratch);
        let binding = queue.queue.binding.clone();
        store
            .enable_catalog_schema(11, OpenMode::ProjectToolProduct)
            .unwrap();
        let receipt = store
            .execute(
                None,
                11,
                |_| Ok(Record::ProjectTeamQueue(queue.clone())),
                true,
            )
            .unwrap();
        assert_eq!(receipt.revision, 12);
        assert!(receipt.intent.is_none());
        if stage == PriorStage::Queued {
            return (store, binding);
        }
        let desk = &store.state.desks[&binding.key.workspace];
        let arm = project_steps::ArmRecord {
            arm: team_dispatch::ArmRecord {
                key: binding.key,
                task: binding.task.task,
                approval_revision: 12,
                workspace_revision: desk.workspace.revision(),
                selection_sha256: binding.selection.digest(),
                request_sha256: binding.request_sha256,
            },
            mode: queue.mode,
        };
        let receipt = store
            .execute(None, 12, |_| Ok(Record::ProjectStep(Write::Arm(arm))), true)
            .unwrap();
        assert_eq!(receipt.revision, 13);
        assert!(receipt.intent.is_none());
        if stage == PriorStage::ArmedEmpty {
            return (store, binding);
        }
        let run = store.state.desks[&binding.key.workspace]
            .workspace
            .get(binding.key)
            .unwrap();
        let turn = project_steps::historical_turn(&binding, run.fence.unwrap(), queue.mode);
        let parsed = ParsedCall::from_complete_fields(
            "prior-fixture-call".into(),
            Tool::ReadText.name(),
            r#"{ "components" : ["docs","example.txt"] }"#.into(),
        )
        .unwrap();
        let requested = project_steps::RequestRecord::from_call(
            Header {
                expected_revision: 13,
                turn,
            },
            &parsed,
        )
        .unwrap();
        let receipt = store
            .execute(
                None,
                13,
                |_| Ok(Record::ProjectStep(Write::Requested(requested))),
                true,
            )
            .unwrap();
        assert_eq!(receipt.revision, 14);
        assert!(receipt.intent.is_none());
        if stage == PriorStage::Requested {
            return (store, binding);
        }
        let mut admit = Admission {
            header: Header {
                expected_revision: 14,
                turn,
            },
            call_sha256: parsed.request_sha256(),
            grant: queue.mode.grant,
            review_sha256: [0; 32],
        };
        admit.review_sha256 = admit.expected_review_sha256();
        let receipt = store
            .execute(
                None,
                14,
                |_| Ok(Record::ProjectStep(Write::Admit(admit))),
                true,
            )
            .unwrap();
        assert_eq!(receipt.revision, 15);
        assert!(receipt.intent.is_none());
        if stage == PriorStage::Admitted {
            return (store, binding);
        }
        let output = OutputBody::Text {
            bytes: 5,
            text: "hello".into(),
        };
        let (_, output_ref) = output.encode(Tool::ReadText).unwrap();
        let local = project_steps::ResultRecord::from_output(
            Header {
                expected_revision: 15,
                turn,
            },
            admit.admission_sha256(),
            Tool::ReadText,
            &output,
        )
        .unwrap();
        let receipt = store
            .execute(
                None,
                15,
                |_| Ok(Record::ProjectStep(Write::LocalResult(local))),
                true,
            )
            .unwrap();
        assert_eq!(receipt.revision, 16);
        assert!(receipt.intent.is_none());
        if stage == PriorStage::LocalReady {
            return (store, binding);
        }
        assert_eq!(stage, PriorStage::DisclosureArmed);
        let mut disclosure = Disclosure {
            header: Header {
                expected_revision: 16,
                turn,
            },
            admission_sha256: admit.admission_sha256(),
            output: output_ref,
            continuation_context_sha256: continuation_context_digest(
                binding.selection.context_sha256,
                binding.request_sha256,
                parsed.request_sha256(),
                output_ref.sha256,
            ),
            continuation_request_sha256: [12; 32],
            review_sha256: [0; 32],
        };
        disclosure.review_sha256 = disclosure.expected_review_sha256();
        let receipt = store
            .execute(
                None,
                16,
                |_| Ok(Record::ProjectStep(Write::DisclosureArm(disclosure))),
                true,
            )
            .unwrap();
        assert_eq!(receipt.revision, 17);
        assert!(receipt.intent.is_none());
        (store, binding)
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_project_prior_exact_startup_cohort_closes_all_stages_without_replay() {
        use pixh_tool_broker::project_protocol::{CloseReason, Terminal};
        use project_prior::PriorStage;
        for stage in [
            PriorStage::Queued,
            PriorStage::ArmedEmpty,
            PriorStage::Requested,
            PriorStage::Admitted,
            PriorStage::LocalReady,
            PriorStage::DisclosureArmed,
        ] {
            let scratch = Scratch::new();
            let (mut store, binding) = private_project_prior_setup(&scratch, stage);
            let expected = store.state.revision;
            let before = store.state.clone();
            let head = store.head;
            let prior = project_prior::capture_current(&store.state, binding.key)
                .unwrap()
                .unwrap();
            assert_eq!(prior.candidate(expected).stage, stage);
            let count: i64 = store
                .conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))
                .unwrap();
            let record = Record::ProjectPrior(prior.record(&store.state).unwrap());
            #[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
            {
                let cohort = project_recovery::capture_recovery(&store.state).unwrap();
                assert_eq!(cohort.len(), 1);
                assert_eq!(cohort.get(&binding.key), Some(&prior));
                let mut wrong_scope = store.state.clone();
                wrong_scope.selected = None;
                assert!(project_recovery::capture_recovery(&wrong_scope).is_err());
                let tx = store
                    .conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap();
                let policy = CatalogWritePolicy {
                    mode: CatalogWriteMode::CompatibleV7ProjectRecovery,
                    local_only: true,
                };
                assert!(matches!(
                    plan_tx_with_policy(
                        &tx,
                        &store.state,
                        store.head,
                        None,
                        expected,
                        |_| Ok(Record::Select(Some(binding.key.workspace))),
                        policy
                    ),
                    Err(StoreError::CapabilitiesDisabled)
                ));
                assert!(matches!(
                    plan_tx_with_policy(
                        &tx,
                        &store.state,
                        store.head,
                        Some(rid(200)),
                        expected,
                        |_| Ok(record.clone()),
                        policy
                    ),
                    Err(StoreError::CapabilitiesDisabled)
                ));
                let planned = plan_tx_with_policy(
                    &tx,
                    &store.state,
                    store.head,
                    None,
                    expected,
                    |_| Ok(record.clone()),
                    policy,
                )
                .unwrap();
                let Plan::New(p) = planned else {
                    panic!("exact recovery plan")
                };
                assert!(p.receipt.intent.is_none());
                assert!(p.next.project_initial_run_idle());
                prior.verify_closed(&p.next, expected).unwrap();
                tx.rollback().unwrap();
            }
            let raw = encode_record(&record);
            assert_eq!(raw[0], if stage == PriorStage::Queued { 33 } else { 30 });
            assert!(record.body_bytes().is_none());
            assert_eq!(
                decode_record(
                    &raw,
                    &store.state,
                    &store.conn,
                    rid(200),
                    PRODUCT_TOOL_VERSION
                )
                .unwrap(),
                record
            );
            for end in 0..raw.len() {
                assert!(
                    decode_record(
                        &raw[..end],
                        &store.state,
                        &store.conn,
                        rid(200),
                        PRODUCT_TOOL_VERSION
                    )
                    .is_err()
                );
            }
            for version in [VERSION, BODY_VERSION, TEAM_VERSION, TEAM_QUEUE_VERSION, 6] {
                assert!(decode_record(&raw, &store.state, &store.conn, rid(200), version).is_err());
            }
            let mut extra = raw.clone();
            extra.push(0);
            assert!(
                decode_record(
                    &extra,
                    &store.state,
                    &store.conn,
                    rid(200),
                    PRODUCT_TOOL_VERSION
                )
                .is_err()
            );
            let mut wrong = raw.clone();
            *wrong.last_mut().unwrap() ^= 1;
            let forged = decode_record(
                &wrong,
                &store.state,
                &store.conn,
                rid(200),
                PRODUCT_TOOL_VERSION,
            )
            .unwrap();
            assert!(store.state.propose(rid(200), &forged).is_err());
            let mut wrong = raw.clone();
            let identity = if stage == PriorStage::Queued {
                binding.key.run.get() + 1
            } else {
                store.state.desks[&binding.key.workspace]
                    .workspace
                    .get(binding.key)
                    .unwrap()
                    .fence
                    .unwrap()
                    .get()
                    + 1
            };
            wrong[33..41].copy_from_slice(&identity.to_le_bytes());
            let forged = decode_record(
                &wrong,
                &store.state,
                &store.conn,
                rid(200),
                PRODUCT_TOOL_VERSION,
            )
            .unwrap();
            assert!(store.state.propose(rid(200), &forged).is_err());
            if stage != PriorStage::Queued {
                let mut wrong = raw.clone();
                let offset = project_steps::HEADER_BYTES;
                wrong[offset] = if wrong[offset] == 1 { 2 } else { 1 };
                let forged = decode_record(
                    &wrong,
                    &store.state,
                    &store.conn,
                    rid(200),
                    PRODUCT_TOOL_VERSION,
                )
                .unwrap();
                assert!(store.state.propose(rid(200), &forged).is_err());
            }
            {
                let tx = store
                    .conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap();
                let staged = plan_tx(
                    &tx,
                    &store.state,
                    store.head,
                    Some(rid(200)),
                    expected,
                    |_| Ok(record),
                    true,
                )
                .unwrap();
                let Plan::New(p) = staged else {
                    panic!("prior closure plan")
                };
                assert_eq!(p.head.revision, expected + 1);
                assert!(p.receipt.intent.is_none());
                prior.verify_closed(&p.next, expected).unwrap();
                tx.rollback().unwrap();
            }
            let (rolled, rolled_head) = reconstruct(&store.conn).unwrap();
            assert_eq!(rolled, before);
            assert_eq!(rolled_head, head);
            drop(store);

            // The actual CatalogActor captures the cohort once on ordinary
            // disabled startup, before any current-session operation.
            if stage == PriorStage::Queued {
                assert!(matches!(
                    CatalogActor::open(
                        scratch.profile(),
                        HostCapabilities {
                            runtime: true,
                            teams: true
                        }
                    ),
                    Err(StoreError::CapabilitiesDisabled)
                ));
                assert!(matches!(
                    CatalogActor::open_with_body_storage(
                        scratch.profile(),
                        HostCapabilities::default()
                    ),
                    Err(StoreError::CapabilitiesDisabled)
                ));
            }
            let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
            let scope = binding.task.scope;
            let candidates = actor
                .prior_project_candidates_fixture(scope, expected)
                .unwrap();
            assert_eq!(candidates, vec![prior.candidate(expected)]);
            assert!(matches!(
                actor.prior_project_candidates_fixture(scope, expected - 1),
                Err(StoreError::RevisionConflict)
            ));
            assert!(
                actor
                    .prior_project_candidates_fixture(
                        pixh_team::Scope {
                            workspace: scope.workspace,
                            epoch: epoch(99)
                        },
                        expected
                    )
                    .is_err()
            );
            assert!(actor.prior_team_candidates(scope, expected).is_err());
            assert!(
                actor
                    .reconcile_prior_team(scope, expected, binding.task.task, binding.key)
                    .is_err()
            );
            assert!(matches!(
                actor.enable_model_runtime(expected),
                Err(StoreError::CapabilitiesDisabled)
            ));
            assert!(matches!(
                actor.enable_team_catalog(expected),
                Err(StoreError::CapabilitiesDisabled)
            ));
            assert!(matches!(
                actor.reconcile_prior_project_fixture(
                    scope,
                    expected,
                    pixh_team::TaskId::new(99).unwrap(),
                    binding.key
                ),
                Err(StoreError::InvalidInput)
            ));
            // A new current-session ordinary run in another workspace is
            // not a project prior candidate; return using a fresh global CAS.
            let other = actor
                .create_workspace(expected, wid(2), epoch(9), "Other scope", 2)
                .unwrap();
            let selected = actor.select_workspace(other, Some(wid(2))).unwrap();
            let other_scope = pixh_team::Scope {
                workspace: wid(2),
                epoch: epoch(9),
            };
            let queued = actor.queue_local(wid(2), epoch(9), selected).unwrap();
            assert_eq!(queued.revision, selected + 1);
            assert!(
                actor
                    .prior_project_candidates_fixture(other_scope, queued.revision)
                    .unwrap()
                    .is_empty()
            );
            assert!(
                actor
                    .reconcile_prior_project_fixture(
                        scope,
                        queued.revision,
                        binding.task.task,
                        binding.key
                    )
                    .is_err()
            );
            // Obtain the real ordinary run ID from its scoped snapshot.
            let other_run = queued
                .runs
                .iter()
                .find(|r| r.workspace_id == "2" && r.workspace_epoch == "9")
                .unwrap();
            let id = other_run.id.parse::<u64>().unwrap();
            let cancelled = actor
                .cancel_queued_local(key(2, 9, id), queued.revision)
                .unwrap();
            let fresh = actor
                .select_workspace(cancelled.revision, Some(scope.workspace))
                .unwrap();
            assert_eq!(
                actor
                    .prior_project_candidates_fixture(scope, fresh)
                    .unwrap(),
                vec![prior.candidate(fresh)]
            );
            let receipt = actor
                .reconcile_prior_project_fixture(scope, fresh, binding.task.task, binding.key)
                .unwrap();
            assert_eq!(receipt.revision, fresh + 1);
            assert!(receipt.intent.is_none());
            assert!(
                actor
                    .prior_project_candidates_fixture(scope, receipt.revision)
                    .unwrap()
                    .is_empty()
            );
            assert!(
                actor
                    .reconcile_prior_project_fixture(
                        scope,
                        receipt.revision,
                        binding.task.task,
                        binding.key
                    )
                    .is_err()
            );
            actor.shutdown().unwrap();
            let store = scratch.store();
            prior.verify_closed(&store.state, fresh).unwrap();
            assert_eq!(store.head.revision, receipt.revision);
            assert_eq!(
                store.head.entries,
                head.entries + receipt.revision - head.revision
            );
            assert_eq!(
                store
                    .conn
                    .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                count
            );
            let desk = &store.state.desks[&scope.workspace];
            let retained = &desk.project_runs[&binding.key.run];
            let read = desk
                .team_runs
                .read_execution(&desk.workspace, store.state.revision, binding.task.task)
                .unwrap()
                .unwrap();
            assert!(read.result.is_none() && read.run.result_id.is_none());
            if stage == PriorStage::Queued {
                assert_eq!(
                    read.run.closed_by,
                    Some(pixh_core::ClosedBy::CancelledBeforeDispatch)
                );
                assert!(read.termination.is_none() && retained.ledger.terminal().is_none());
            } else {
                assert_eq!(read.run.closed_by, Some(pixh_core::ClosedBy::ConfirmedExit));
                assert_eq!(read.termination, Some(ModelEndReason::RemoteOutcomeUnknown));
                assert_eq!(
                    retained.ledger.terminal(),
                    Some(Terminal::Closed(CloseReason::PriorUnknown))
                );
            }
            if stage == PriorStage::ArmedEmpty {
                assert!(retained.ledger.call().is_none() && retained.ledger.admission().is_none());
            }
            drop(store);
            let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
            assert!(
                actor
                    .prior_project_candidates_fixture(scope, receipt.revision)
                    .unwrap()
                    .is_empty()
            );
            actor.shutdown().unwrap();
        }
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_v7_startup_cohorts_are_disjoint_and_close_without_replay() {
        use pixh_team::{Command as T, TaskKind};
        use project_prior::PriorStage;
        for ordinary_armed in [false, true] {
            let scratch = Scratch::new();
            let (mut store, closed, mut project) = private_project_queue_fixture(&scratch);
            let scope = project.queue.binding.task.scope;
            let mut rev = store.state.revision;
            // Prepare both assigned tasks before either has a retained open run.
            let ordinary_task = pixh_team::TaskId::new(rev + 1).unwrap();
            let created = store
                .execute(
                    None,
                    rev,
                    |state| {
                        team::local_record(
                            state,
                            scope,
                            TeamAction::CreateTask {
                                kind: TaskKind::PlannedExecution,
                                title: "Ordinary retained fixture".into(),
                                description: "No effect".into(),
                                dependencies: vec![],
                            },
                        )
                    },
                    true,
                )
                .unwrap();
            rev = created.revision;
            let assigned = store
                .execute(
                    None,
                    rev,
                    |state| {
                        team::local_record(
                            state,
                            scope,
                            TeamAction::Change(T::Assign {
                                task: ordinary_task,
                                expected_assignment_revision: rev,
                                member: Some(closed.task.member),
                            }),
                        )
                    },
                    true,
                )
                .unwrap();
            rev = assigned.revision;
            store
                .enable_catalog_schema(rev, OpenMode::ProjectToolProduct)
                .unwrap();
            let Record::TeamQueue(rebased) = store
                .state
                .team_queue_record(
                    rev,
                    project.queue.binding.task.clone(),
                    project.queue.binding.selection.clone(),
                    project.queue.binding.request_sha256,
                )
                .unwrap()
            else {
                panic!("project queue");
            };
            project.queue = rebased;
            let project_binding = project.queue.binding.clone();
            let queued = store
                .execute(
                    None,
                    rev,
                    |_| Ok(Record::ProjectTeamQueue(project.clone())),
                    true,
                )
                .unwrap();
            assert!(queued.intent.is_none());
            rev = queued.revision;
            let snapshot = team::read(&store.state, scope, rev).unwrap();
            let task = &snapshot
                .tasks
                .iter()
                .find(|row| row.task.id == ordinary_task)
                .unwrap()
                .task;
            let record = store
                .state
                .team_queue_record(
                    rev,
                    team_dispatch::TaskExpectation {
                        scope,
                        task: ordinary_task,
                        task_revision: task.modified_revision,
                        assignment_revision: task.assignment_revision,
                        dependency_revision: task.dependency_revision,
                        member: closed.task.member,
                        member_revision: closed.task.member_revision,
                    },
                    closed.selection.clone(),
                    [6; 32],
                )
                .unwrap();
            let Record::TeamQueue(ref ordinary_queue) = record else {
                panic!("ordinary queue");
            };
            let ordinary = ordinary_queue.binding.clone();
            let queued = store.execute(None, rev, |_| Ok(record), true).unwrap();
            assert!(queued.intent.is_none());
            rev = queued.revision;
            let armed_binding = if ordinary_armed {
                &ordinary
            } else {
                &project_binding
            };
            let arm = team_dispatch::ArmRecord {
                key: armed_binding.key,
                task: armed_binding.task.task,
                approval_revision: rev,
                workspace_revision: store.state.desks[&scope.workspace].workspace.revision(),
                selection_sha256: armed_binding.selection.digest(),
                request_sha256: armed_binding.request_sha256,
            };
            let receipt = if ordinary_armed {
                // Historical fixture only; no worker exists and the launch
                // intent is never consumed or dispatched.
                let r = store
                    .execute(None, rev, |_| Ok(Record::TeamArm(arm)), false)
                    .unwrap();
                assert!(matches!(r.intent, Some(Intent::Launch { .. })));
                r
            } else {
                let r = store
                    .execute(
                        None,
                        rev,
                        |_| {
                            Ok(Record::ProjectStep(project_steps::Write::Arm(
                                project_steps::ArmRecord {
                                    arm,
                                    mode: project.mode,
                                },
                            )))
                        },
                        true,
                    )
                    .unwrap();
                assert!(r.intent.is_none());
                r
            };
            rev = receipt.revision;
            drop(store);
            let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
            assert!(actor.prior_team_candidates(scope, rev).is_err()); // legacy exact5
            let ordinary_prior = actor
                .prior_ordinary_v7_candidates_fixture(scope, rev)
                .unwrap();
            assert_eq!(ordinary_prior.len(), 1);
            assert_eq!(ordinary_prior[0].binding, ordinary);
            let project_prior = actor.prior_project_candidates_fixture(scope, rev).unwrap();
            assert_eq!(project_prior.len(), 1);
            assert_eq!(project_prior[0].key, project_binding.key);
            assert_eq!(
                project_prior[0].stage,
                if ordinary_armed {
                    PriorStage::Queued
                } else {
                    PriorStage::ArmedEmpty
                }
            );
            assert!(
                actor
                    .prior_ordinary_v7_candidates_fixture(scope, rev - 1)
                    .is_err()
            );
            assert!(
                actor
                    .reconcile_prior_ordinary_v7_fixture(
                        scope,
                        rev,
                        project_binding.task.task,
                        project_binding.key
                    )
                    .is_err()
            );
            assert!(
                actor
                    .reconcile_prior_project_fixture(scope, rev, ordinary.task.task, ordinary.key)
                    .is_err()
            );
            assert!(
                actor
                    .reconcile_prior_ordinary_v7_fixture(scope, rev, closed.task.task, closed.key)
                    .is_err()
            );
            let done = actor
                .reconcile_prior_ordinary_v7_fixture(scope, rev, ordinary.task.task, ordinary.key)
                .unwrap();
            assert_eq!(done.revision, rev + 1);
            assert!(done.intent.is_none());
            assert!(
                actor
                    .prior_ordinary_v7_candidates_fixture(scope, done.revision)
                    .unwrap()
                    .is_empty()
            );
            assert!(
                actor
                    .reconcile_prior_project_fixture(
                        scope,
                        rev,
                        project_binding.task.task,
                        project_binding.key
                    )
                    .is_err()
            );
            assert_eq!(
                actor
                    .prior_project_candidates_fixture(scope, done.revision)
                    .unwrap()[0]
                    .key,
                project_binding.key
            );
            let finished = actor
                .reconcile_prior_project_fixture(
                    scope,
                    done.revision,
                    project_binding.task.task,
                    project_binding.key,
                )
                .unwrap();
            assert_eq!(finished.revision, done.revision + 1);
            assert!(finished.intent.is_none());
            assert!(
                actor
                    .prior_project_candidates_fixture(scope, finished.revision)
                    .unwrap()
                    .is_empty()
            );
            assert!(!actor.model_runtime_setup_state().unwrap().runtime_enabled);
            assert!(!actor.team_catalog_setup_state().unwrap().team_enabled);
            actor.shutdown().unwrap();
            let store = scratch.store();
            let desk = &store.state.desks[&scope.workspace];
            let read = desk
                .team_runs
                .read_execution(&desk.workspace, finished.revision, ordinary.task.task)
                .unwrap()
                .unwrap();
            assert_eq!(read.run.phase, RunPhase::Closed);
            assert!(read.result.is_none() && read.run.result_id.is_none());
            assert_eq!(
                read.termination,
                if ordinary_armed {
                    Some(ModelEndReason::RemoteOutcomeUnknown)
                } else {
                    None
                }
            );
            assert!(!desk.project_runs.contains_key(&ordinary.key.run));
            assert_eq!(
                desk.workspace.get(project_binding.key).unwrap().phase,
                RunPhase::Closed
            );
            assert_eq!(
                desk.workspace.get(closed.key).unwrap().phase,
                RunPhase::Closed
            );
            drop(store);
            let reopened =
                CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
            assert!(
                reopened
                    .prior_ordinary_v7_candidates_fixture(scope, finished.revision)
                    .unwrap()
                    .is_empty()
            );
            assert!(
                reopened
                    .prior_project_candidates_fixture(scope, finished.revision)
                    .unwrap()
                    .is_empty()
            );
            reopened.shutdown().unwrap();
        }
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_project_stop_observations_are_atomic_scoped_latches_and_recover() {
        use pixh_tool_broker::project_protocol::{CloseReason, Terminal};
        use project_prior::{Observation, PriorStage};
        for stage in [
            PriorStage::Queued,
            PriorStage::ArmedEmpty,
            PriorStage::Requested,
            PriorStage::Admitted,
            PriorStage::LocalReady,
            PriorStage::DisclosureArmed,
        ] {
            for kind in [Observation::Cancel, Observation::Revoke] {
                let scratch = Scratch::new();
                let (mut store, binding) = private_project_prior_setup(&scratch, stage);
                let expected = store.state.revision;
                let before = store.state.clone();
                let head = store.head;
                let prior = project_prior::capture_current(&before, binding.key)
                    .unwrap()
                    .unwrap();
                // Same immutable startup cohort can't authorize a changed
                // history. A fresh leased actor after crash may recapture it.
                let startup = project_prior::capture_startup(&before).unwrap();
                let record = Record::ProjectPrior(prior.observation_record(&before, kind).unwrap());
                let raw = encode_record(&record);
                assert_eq!(raw[0], if kind == Observation::Cancel { 34 } else { 35 });
                assert_eq!(raw[1], if stage == PriorStage::Queued { 33 } else { 30 });
                assert!(record.body_bytes().is_none());
                assert_eq!(
                    decode_record(&raw, &before, &store.conn, rid(200), PRODUCT_TOOL_VERSION)
                        .unwrap(),
                    record
                );
                for version in [VERSION, BODY_VERSION, TEAM_VERSION, TEAM_QUEUE_VERSION, 6] {
                    assert!(decode_record(&raw, &before, &store.conn, rid(200), version).is_err());
                }
                for end in 0..raw.len() {
                    assert!(
                        decode_record(
                            &raw[..end],
                            &before,
                            &store.conn,
                            rid(200),
                            PRODUCT_TOOL_VERSION
                        )
                        .is_err()
                    );
                }
                let mut forged = raw.clone();
                *forged.last_mut().unwrap() ^= 1;
                let forged = decode_record(
                    &forged,
                    &before,
                    &store.conn,
                    rid(200),
                    PRODUCT_TOOL_VERSION,
                )
                .unwrap();
                assert!(before.propose(rid(200), &forged).is_err());
                let mut wrong = raw.clone();
                wrong[34..42].copy_from_slice(&99u64.to_le_bytes()); // queued run or armed fence
                let wrong =
                    decode_record(&wrong, &before, &store.conn, rid(200), PRODUCT_TOOL_VERSION)
                        .unwrap();
                assert!(before.propose(rid(200), &wrong).is_err());
                let mut foreign = raw.clone();
                let scope_at = if stage == PriorStage::Queued { 18 } else { 10 };
                foreign[scope_at..scope_at + 8].copy_from_slice(&99u64.to_le_bytes());
                let wrong = decode_record(
                    &foreign,
                    &before,
                    &store.conn,
                    rid(200),
                    PRODUCT_TOOL_VERSION,
                )
                .unwrap();
                assert!(before.propose(rid(200), &wrong).is_err());
                // No observation yet: relabeling armed bytes as stop confirmation cannot close.
                if stage != PriorStage::Queued {
                    let mut stop = raw.clone();
                    stop[0] = 36;
                    let wrong =
                        decode_record(&stop, &before, &store.conn, rid(200), PRODUCT_TOOL_VERSION)
                            .unwrap();
                    assert!(before.propose(rid(200), &wrong).is_err());
                }
                let count: i64 = store
                    .conn
                    .query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))
                    .unwrap();
                {
                    let tx = store
                        .conn
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .unwrap();
                    let Plan::New(p) = plan_tx(
                        &tx,
                        &before,
                        head,
                        Some(rid(200)),
                        expected,
                        |_| Ok(record.clone()),
                        true,
                    )
                    .unwrap() else {
                        panic!("observation plan")
                    };
                    assert_eq!(p.head.revision, expected + 1);
                    assert!(p.receipt.intent.is_none());
                    tx.rollback().unwrap();
                }
                assert_eq!(reconstruct(&store.conn).unwrap(), (before.clone(), head));
                let receipt = store
                    .execute(None, expected, |_| Ok(record.clone()), true)
                    .unwrap();
                assert_eq!(receipt.revision, expected + 1);
                assert!(receipt.intent.is_none());
                assert!(store.state.propose(rid(201), &record).is_err());
                assert!(startup[&binding.key].record(&store.state).is_err());
                let desk = &store.state.desks[&binding.key.workspace];
                let retained = &desk.project_runs[&binding.key.run];
                assert_eq!(
                    retained.cancel_revision,
                    (kind == Observation::Cancel).then_some(receipt.revision)
                );
                assert_eq!(
                    retained.revocation_revision,
                    (kind == Observation::Revoke).then_some(receipt.revision)
                );
                let run = desk.workspace.get(binding.key).unwrap();
                assert!(run.cancel_requested && run.result_id.is_none());
                if stage == PriorStage::Queued {
                    assert_eq!(run.phase, RunPhase::Closed);
                    assert_eq!(
                        run.closed_by,
                        Some(pixh_core::ClosedBy::CancelledBeforeDispatch)
                    );
                    assert!(retained.ledger.terminal().is_none());
                    assert!(
                        project_prior::capture_current(&store.state, binding.key)
                            .unwrap()
                            .is_none()
                    );
                    drop(store);
                    let actor =
                        CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
                    assert!(
                        actor
                            .prior_project_candidates_fixture(binding.task.scope, receipt.revision)
                            .unwrap()
                            .is_empty()
                    );
                    actor.shutdown().unwrap();
                    continue;
                }
                assert_eq!(run.phase, RunPhase::DispatchUncertain);
                let latched = project_prior::capture_current(&store.state, binding.key)
                    .unwrap()
                    .unwrap();
                assert_eq!(latched.candidate(receipt.revision).stage, stage);
                assert!(latched.candidate(receipt.revision).cancel_requested);
                let duplicate =
                    Record::ProjectPrior(latched.observation_record(&store.state, kind).unwrap());
                assert!(store.state.propose(rid(201), &duplicate).is_err());
                // Different observation may commit once while already stopping;
                // for an armed turn the fenced core latch never emits a second action.
                let other = if kind == Observation::Cancel {
                    Observation::Revoke
                } else {
                    Observation::Cancel
                };
                let other_record =
                    Record::ProjectPrior(latched.observation_record(&store.state, other).unwrap());
                let receipt = store
                    .execute(None, receipt.revision, |_| Ok(other_record), true)
                    .unwrap();
                assert!(receipt.intent.is_none());
                let both = project_prior::capture_current(&store.state, binding.key)
                    .unwrap()
                    .unwrap();
                let candidate = both.candidate(receipt.revision);
                assert!(candidate.cancel_requested && candidate.grant_revoked);
                assert!(latched.record(&store.state).is_err());
                if kind == Observation::Cancel {
                    // Exact observed-stop record; no ordinary close, result or
                    // separate request is allowed after the durable latch.
                    let end =
                        Record::ProjectPrior(both.observed_stop_record(&store.state).unwrap());
                    let raw = encode_record(&end);
                    assert_eq!(raw[0], 36);
                    assert_eq!(
                        decode_record(
                            &raw,
                            &store.state,
                            &store.conn,
                            rid(202),
                            PRODUCT_TOOL_VERSION
                        )
                        .unwrap(),
                        end
                    );
                    let closed = store
                        .execute(None, receipt.revision, |_| Ok(end), true)
                        .unwrap();
                    assert!(closed.intent.is_none());
                    let desk = &store.state.desks[&binding.key.workspace];
                    let read = desk
                        .team_runs
                        .read_execution(&desk.workspace, closed.revision, binding.task.task)
                        .unwrap()
                        .unwrap();
                    assert_eq!(read.termination, Some(ModelEndReason::RemoteOutcomeUnknown));
                    assert!(read.result.is_none() && read.run.cancel_requested);
                    assert_eq!(
                        desk.project_runs[&binding.key.run].ledger.terminal(),
                        Some(Terminal::Closed(CloseReason::ObservedStopUnknown))
                    );
                    let final_state = store.state.clone();
                    let final_head = store.head;
                    drop(store);
                    let reopened = scratch.store();
                    assert_eq!(
                        (reopened.state.clone(), reopened.head),
                        (final_state, final_head)
                    );
                    assert_eq!(
                        reopened
                            .conn
                            .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                                .get::<_, i64>(0))
                            .unwrap(),
                        count
                    );
                } else {
                    // Actual actor cold reopen captures exact prior latch with
                    // no worker/permit. Local confirmation stays remote unknown.
                    drop(store);
                    let actor =
                        CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
                    assert_eq!(
                        actor
                            .prior_project_candidates_fixture(binding.task.scope, receipt.revision)
                            .unwrap(),
                        vec![candidate]
                    );
                    let close = actor
                        .reconcile_prior_project_fixture(
                            binding.task.scope,
                            receipt.revision,
                            binding.task.task,
                            binding.key,
                        )
                        .unwrap();
                    assert!(close.intent.is_none());
                    actor.shutdown().unwrap();
                    let reopened = scratch.store();
                    both.verify_closed(&reopened.state, receipt.revision)
                        .unwrap();
                    assert_eq!(
                        reopened
                            .conn
                            .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                                .get::<_, i64>(0))
                            .unwrap(),
                        count
                    );
                }
            }
        }
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_project_stop_and_success_race_never_replaces_reviewed_result_or_accepts_late_body() {
        use pixh_core::{ResultId, Review};
        use pixh_tool_broker::project_protocol::{BodyRef, Header};
        use project_prior::{Observation, PriorStage};
        use project_steps::{FinishRecord, ReviewRecord, Write};
        for stop_first in [true, false] {
            let scratch = Scratch::new();
            let (mut store, binding) =
                private_project_prior_setup(&scratch, PriorStage::DisclosureArmed);
            let expected = store.state.revision;
            let prior = project_prior::capture_current(&store.state, binding.key)
                .unwrap()
                .unwrap();
            let stop = Record::ProjectPrior(
                prior
                    .observation_record(&store.state, Observation::Revoke)
                    .unwrap(),
            );
            let retained =
                &store.state.desks[&binding.key.workspace].project_runs[&binding.key.run];
            let header = Header {
                expected_revision: expected,
                turn: retained.ledger.turn().unwrap(),
            };
            let disclosure_sha = retained.ledger.disclosure().unwrap().disclosure_sha256();
            let body = "fixed final synthetic result";
            let finish = |revision| {
                Record::ProjectStep(Write::Finish(
                    FinishRecord::from_text(
                        Header {
                            expected_revision: revision,
                            ..header
                        },
                        disclosure_sha,
                        body,
                    )
                    .unwrap(),
                ))
            };
            let count: i64 = store
                .conn
                .query_row("SELECT count(*) FROM transcript_body", [], |r| r.get(0))
                .unwrap();
            if stop_first {
                let receipt = store.execute(None, expected, |_| Ok(stop), true).unwrap();
                // Fresh CAS alone does not make a late CompletionEvidence valid.
                let late = finish(receipt.revision);
                assert!(
                    store
                        .execute(None, receipt.revision, |_| Ok(late), true)
                        .is_err()
                );
                let latched = project_prior::capture_current(&store.state, binding.key)
                    .unwrap()
                    .unwrap();
                let terminal =
                    Record::ProjectPrior(latched.observed_stop_record(&store.state).unwrap());
                let closed = store
                    .execute(None, receipt.revision, |_| Ok(terminal), true)
                    .unwrap();
                assert!(closed.intent.is_none());
                assert_eq!(
                    store
                        .conn
                        .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                            .get::<_, i64>(0))
                        .unwrap(),
                    count
                );
            } else {
                let request = rid(200);
                let completed = store
                    .execute(Some(request), expected, |_| Ok(finish(expected)), true)
                    .unwrap();
                let id = ResultId::new(request.get()).unwrap();
                let review = Record::ProjectStep(Write::Review(ReviewRecord {
                    header: Header {
                        expected_revision: completed.revision,
                        ..header
                    },
                    result: id,
                    final_body: BodyRef::from_bytes(body.as_bytes()).unwrap(),
                    disclosure_sha256: disclosure_sha,
                    accept: true,
                }));
                let reviewed = store
                    .execute(None, completed.revision, |_| Ok(review), true)
                    .unwrap();
                let mut stale = encode_record(&stop);
                stale[2..10].copy_from_slice(&reviewed.revision.to_le_bytes());
                let stop = decode_record(
                    &stale,
                    &store.state,
                    &store.conn,
                    rid(202),
                    PRODUCT_TOOL_VERSION,
                )
                .unwrap();
                assert!(store.state.propose(rid(202), &stop).is_err());
                let desk = &store.state.desks[&binding.key.workspace];
                let read = desk
                    .team_runs
                    .read_execution(&desk.workspace, reviewed.revision, binding.task.task)
                    .unwrap()
                    .unwrap();
                assert_eq!(read.run.result_id, Some(id));
                assert!(matches!(read.run.review, Review::Accepted(_)));
                assert!(!read.run.cancel_requested && read.termination.is_none());
                assert_eq!(read.result.unwrap().body, body);
                assert_eq!(
                    store
                        .conn
                        .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                            .get::<_, i64>(0))
                        .unwrap(),
                    count + 1
                );
            }
        }
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_project_prior_cohort_never_recaptures_current_session_project_queue() {
        let scratch = Scratch::new();
        let (mut store, _, queue) = private_project_queue_fixture(&scratch);
        store
            .enable_catalog_schema(11, OpenMode::ProjectToolProduct)
            .unwrap();
        let cohort = project_prior::capture_startup(&store.state).unwrap();
        assert!(cohort.is_empty());
        let key = queue.queue.binding.key;
        store
            .execute(None, 11, |_| Ok(Record::ProjectTeamQueue(queue)), true)
            .unwrap();
        assert!(
            project_prior::capture_current(&store.state, key)
                .unwrap()
                .is_some()
        );
        assert!(!cohort.contains_key(&key));
        // Only an actual new lease startup may make this prior eligible.
        drop(store);
        let store = scratch.store();
        assert!(
            project_prior::capture_startup(&store.state)
                .unwrap()
                .contains_key(&key)
        );
    }

    #[cfg(feature = "project-tool-product")]
    #[test]
    fn private_project_schema_refuses_legacy_jump_nonclosed_and_foreign_backup() {
        // Unsupported versions cannot silently chain migrations.
        for mode in [OpenMode::Ordinary, OpenMode::Body, OpenMode::Team] {
            let scratch = Scratch::new();
            let mut store = CatalogStore::open_version(scratch.profile(), mode).unwrap();
            let version = schema_version(&store.conn).unwrap();
            let root = store.profile.root().to_owned();
            let bytes = fs::read(root.join(DB)).unwrap();
            assert!(matches!(
                store.enable_catalog_schema(0, OpenMode::ProjectToolProduct),
                Err(StoreError::UnsupportedSchema)
            ));
            drop(store);
            let store = scratch.store();
            assert_eq!(schema_version(&store.conn).unwrap(), version);
            assert_eq!(fs::read(root.join(DB)).unwrap(), bytes);
            assert!(!root.join(PRE_PROJECT_TOOL_V5_BACKUP).exists());
        }
        let scratch = Scratch::new();
        let (actor, binding, _) = staged_team_arm_queue(&scratch);
        actor.shutdown().unwrap();
        let mut store = scratch.store();
        let root = store.profile.root().to_owned();
        assert!(matches!(
            store.enable_catalog_schema(6, OpenMode::ProjectToolProduct),
            Err(StoreError::Unavailable)
        ));
        assert!(!root.join(PRE_PROJECT_TOOL_V5_BACKUP).exists());
        let workspace_revision = store.state.desks[&wid(1)].workspace.revision();
        store
            .execute(
                None,
                6,
                |_| {
                    Ok(Record::TeamQueueCancel {
                        workspace_revision,
                        key: binding.key,
                    })
                },
                true,
            )
            .unwrap();
        assert!(matches!(
            store.enable_catalog_schema(6, OpenMode::ProjectToolProduct),
            Err(StoreError::RevisionConflict)
        ));
        fs::write(root.join(PRE_PROJECT_TOOL_V5_BACKUP), b"foreign").unwrap();
        let before = store.state.clone();
        let head = store.head;
        assert!(matches!(
            store.enable_catalog_schema(7, OpenMode::ProjectToolProduct),
            Err(StoreError::UnsafeStore)
        ));
        assert!(matches!(store.available(), Err(StoreError::Unavailable)));
        drop(store);
        let store = scratch.store();
        assert_eq!(schema_version(&store.conn).unwrap(), TEAM_QUEUE_VERSION);
        assert_eq!(store.state, before);
        assert_eq!(store.head, head);
        assert_eq!(
            fs::read(root.join(PRE_PROJECT_TOOL_V5_BACKUP)).unwrap(),
            b"foreign"
        );
    }

    #[cfg(all(feature = "project-tool-product", feature = "tool-execution-rehearsal"))]
    #[test]
    fn private_project_schema_never_converts_v6_fixture_or_downgrades_v7() {
        let scratch = Scratch::new();
        let actor = setup_tool_fixture_actor(&scratch, true);
        actor.shutdown().unwrap();
        let mut store = scratch.store();
        assert_eq!(schema_version(&store.conn).unwrap(), TOOL_FIXTURE_VERSION);
        assert!(matches!(
            store.enable_catalog_schema(2, OpenMode::ProjectToolProduct),
            Err(StoreError::UnsupportedSchema)
        ));
        drop(store);
        let store = scratch.store();
        assert_eq!(schema_version(&store.conn).unwrap(), TOOL_FIXTURE_VERSION);
        drop(store);
        #[cfg(all(
            feature = "provider-protocol-journal",
            feature = "team-execution-product"
        ))]
        unified_read_candidate::assert_fixture(scratch.profile(), TOOL_FIXTURE_VERSION, &[]);

        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Private", 2)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        actor.enable_team_catalog(2).unwrap();
        actor.enable_team_queue_fixture(2).unwrap();
        actor.shutdown().unwrap();
        let mut store = scratch.store();
        store
            .enable_catalog_schema(2, OpenMode::ProjectToolProduct)
            .unwrap();
        assert!(matches!(
            store.enable_catalog_schema(2, OpenMode::ToolFixture),
            Err(StoreError::UnsupportedSchema)
        ));
        drop(store);
        let mut store = scratch.store();
        assert_eq!(schema_version(&store.conn).unwrap(), PRODUCT_TOOL_VERSION);
        assert!(matches!(
            store.enable_catalog_schema(2, OpenMode::TeamQueue),
            Err(StoreError::UnsupportedSchema)
        ));
        drop(store);
        assert_eq!(
            schema_version(&scratch.store().conn).unwrap(),
            PRODUCT_TOOL_VERSION
        );
    }

    #[test]
    fn staged_team_arm_actor_fresh_commit_only_and_no_restart_replay() {
        let scratch = Scratch::new();
        let (actor, binding, record) = staged_team_arm_queue(&scratch);
        let mut wrong = record;
        wrong.request_sha256[0] ^= 1;
        assert!(actor.team_arm_fixture(6, wrong).is_err());
        assert!(actor.team_arm_fixture(5, record).is_err());
        assert_eq!(actor.snapshot().unwrap().revision, 6);
        // Test-only synthetic record, not native approval or a model request.
        let receipt = actor.team_arm_fixture(6, record).unwrap();
        assert_eq!(receipt.disposition, Disposition::Committed);
        assert_eq!(receipt.revision, 7);
        let Some(Intent::Launch { key, fence }) = receipt.intent else {
            panic!("fresh core intent")
        };
        assert_eq!(key, binding.key);
        assert!(actor.team_arm_fixture(6, record).is_err());
        assert!(
            actor
                .team_arm_fixture(
                    7,
                    team_dispatch::ArmRecord {
                        approval_revision: 7,
                        workspace_revision: 2,
                        ..record
                    }
                )
                .is_err()
        );
        assert!(actor.team_queue_cancel_fixture(7, key).is_err());
        assert_eq!(actor.snapshot().unwrap().revision, 7);
        actor.shutdown().unwrap();
        {
            let mut store = scratch.store();
            let run = store.state.desks[&wid(1)].workspace.get(key).unwrap();
            assert_eq!(run.phase, RunPhase::DispatchUncertain);
            assert_eq!(run.fence, Some(fence));
            assert!(run.result_id.is_none());
            let typed = Record::TeamArm(record);
            let raw = encode_record(&typed);
            assert_eq!(raw[0], 12);
            assert_eq!(
                decode_record(
                    &raw,
                    &store.state,
                    &store.conn,
                    receipt.request_id,
                    TEAM_QUEUE_VERSION
                )
                .unwrap(),
                typed
            );
            assert!(
                decode_record(
                    &raw,
                    &store.state,
                    &store.conn,
                    receipt.request_id,
                    TEAM_VERSION
                )
                .is_err()
            );
            let duplicate = store
                .execute(Some(receipt.request_id), 6, |_| Ok(typed), false)
                .unwrap();
            assert_eq!(duplicate.disposition, Disposition::AlreadyCommitted);
            assert!(duplicate.intent.is_none());
            assert_eq!(store.head.revision, 7);
        }
        let reopened = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert!(!reopened.team_catalog_setup_state().unwrap().team_enabled);
        assert!(
            reopened
                .team_arm_fixture(
                    7,
                    team_dispatch::ArmRecord {
                        approval_revision: 7,
                        workspace_revision: 2,
                        ..record
                    }
                )
                .is_err()
        );
        assert_eq!(
            reopened
                .team_queue_read_fixture(binding.task.scope, 7, binding.task.task)
                .unwrap(),
            Some(binding)
        );
        assert_eq!(reopened.snapshot().unwrap().revision, 7);
        reopened.shutdown().unwrap();
    }

    #[test]
    fn staged_team_arm_crash_before_and_after_commit_preserves_uncertainty() {
        let scratch = Scratch::new();
        let (actor, binding, record) = staged_team_arm_queue(&scratch);
        actor.shutdown().unwrap();
        let (before, head) = {
            let store = scratch.store();
            assert_eq!(fixed_team_arm_record(&store.state), record);
            (store.state.clone(), store.head)
        };
        crash(&scratch, "team-arm-before", 97);
        {
            let store = scratch.store();
            assert_eq!(store.state, before);
            assert_eq!(store.head, head);
        }
        crash(&scratch, "team-arm-after", 98);
        let mut store = scratch.store();
        assert_eq!(store.head.entries, head.entries + 1);
        assert_eq!(store.head.revision, head.revision + 1);
        let run = store.state.desks[&wid(1)]
            .workspace
            .get(binding.key)
            .unwrap();
        assert_eq!(run.phase, RunPhase::DispatchUncertain);
        assert!(run.fence.is_some() && run.result_id.is_none());
        let receipt = store
            .execute(Some(rid(91)), 6, |_| Ok(Record::TeamArm(record)), false)
            .unwrap();
        assert_eq!(receipt.disposition, Disposition::AlreadyCommitted);
        assert!(receipt.intent.is_none());
        assert_eq!(store.head.entries, head.entries + 1);
    }

    #[cfg(feature = "team-execution-wave-rehearsal")]
    mod team_wave_tests;

    #[cfg(feature = "team-execution-product")]
    #[test]
    fn product_team_admission_checks_config_and_only_live_fence_may_end() {
        use pixh_team::{Command as T, MemberKind, Scope, TaskKind};
        let scratch = Scratch::new();
        let scope = Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 2)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        actor.enable_team_catalog(2).unwrap();
        let member = actor
            .mutate_team(
                scope,
                2,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: "Fixture seat".into(),
                    role_label: "Reviewer".into(),
                },
            )
            .unwrap()
            .snapshot
            .members[0]
            .clone();
        let created = actor
            .mutate_team(
                scope,
                3,
                TeamAction::CreateTask {
                    kind: TaskKind::PlannedExecution,
                    title: "Fixture task".into(),
                    description: "No network".into(),
                    dependencies: vec![],
                },
            )
            .unwrap();
        let task = &created.snapshot.tasks[0].task;
        let assigned = actor
            .mutate_team(
                scope,
                4,
                TeamAction::Change(T::Assign {
                    task: task.id,
                    expected_assignment_revision: task.assignment_revision,
                    member: Some(member.id),
                }),
            )
            .unwrap();
        let task = &assigned.snapshot.tasks[0].task;
        actor.enable_team_execution(5).unwrap();
        actor.enable_model_runtime(5).unwrap();
        let profile = actor
            .create_provider_profile(
                0,
                ApprovedProviderMetadata::confirmed_by_host(
                    "https://example.org/v1/chat/completions",
                    "fixture-model",
                    ProfileMode::Anonymous,
                )
                .unwrap(),
            )
            .unwrap();
        let profile = actor
            .set_provider_profile_state(
                profile.catalog_revision,
                profile.version,
                ProfileState::Enabled,
            )
            .unwrap();
        let preview = actor
            .preview_team_member_profile(TeamMemberProfileRequest {
                scope,
                expected_revision: 5,
                member: member.id,
                member_revision: member.config_revision,
                expected_binding_revision: None,
                provider_catalog_revision: profile.catalog_revision,
                profile: profile.version,
            })
            .unwrap();
        let (_, configured) = actor.bind_team_member_profile(preview).unwrap();
        let task = TeamTaskExpectation {
            scope,
            task: task.id,
            task_revision: task.modified_revision,
            assignment_revision: task.assignment_revision,
            dependency_revision: task.dependency_revision,
            member: member.id,
            member_revision: member.config_revision,
        };
        let selection = ModelSelection {
            profile_id: profile.version.id,
            profile_revision: profile.version.revision,
            model: "fixture-model".into(),
            context_sha256: [2; 32],
        };
        let mut forged = configured.clone();
        forged.binding_revision -= 1;
        assert!(
            actor
                .admit_team_execution(6, task.clone(), forged, selection.clone(), [3; 32])
                .is_err()
        );
        assert!(
            actor
                .admit_team_execution(
                    5,
                    task.clone(),
                    configured.clone(),
                    selection.clone(),
                    [3; 32]
                )
                .is_err()
        );
        assert!(actor.snapshot().unwrap().runs.is_empty());
        let (receipt, armed) = actor
            .admit_team_execution(
                6,
                task.clone(),
                configured.clone(),
                selection.clone(),
                [3; 32],
            )
            .unwrap();
        let Some(Intent::Launch { key, fence }) = receipt.intent else {
            panic!("missing fresh launch intent")
        };
        assert_eq!(receipt.revision, 8);
        assert_eq!(armed.binding.key, key);
        assert_eq!(armed.run.fence, Some(fence));
        assert_eq!(armed.run.phase, RunPhase::DispatchUncertain);
        assert!(
            actor
                .admit_team_execution(8, task, configured, selection, [3; 32])
                .is_err()
        );
        let target = TeamFencedTarget::from_binding(&armed.binding, fence);
        let mut foreign = target;
        foreign.request_sha256 = [4; 32];
        assert!(
            actor
                .settle_team_execution(
                    8,
                    TeamSettlement::End {
                        target: foreign,
                        reason: ModelEndReason::NotAttempted
                    }
                )
                .is_err()
        );
        assert!(
            actor
                .settle_team_execution(
                    7,
                    TeamSettlement::End {
                        target,
                        reason: ModelEndReason::NotAttempted
                    }
                )
                .is_err()
        );
        // This test never polls a provider. A unique owner can prove not attempted.
        let done = actor
            .settle_team_execution(
                8,
                TeamSettlement::End {
                    target,
                    reason: ModelEndReason::NotAttempted,
                },
            )
            .unwrap();
        assert_eq!(done.revision, 9);
        assert!(done.intent.is_none());
        let state = actor
            .team_execution_read_fixture(scope, 9, armed.binding.task.task)
            .unwrap()
            .unwrap();
        assert_eq!(state.run.phase, RunPhase::Closed);
        assert_eq!(state.termination, Some(ModelEndReason::NotAttempted));
        assert!(state.result.is_none());
        assert!(
            actor
                .settle_team_execution(
                    9,
                    TeamSettlement::End {
                        target,
                        reason: ModelEndReason::NotAttempted
                    }
                )
                .is_err()
        );
        actor.shutdown().unwrap();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let state = actor
            .team_execution_read_fixture(scope, 9, armed.binding.task.task)
            .unwrap()
            .unwrap();
        assert_eq!(state.termination, Some(ModelEndReason::NotAttempted));
        assert!(
            actor
                .settle_team_execution(
                    9,
                    TeamSettlement::End {
                        target,
                        reason: ModelEndReason::NotAttempted
                    }
                )
                .is_err()
        );
        actor.shutdown().unwrap();
    }
    #[cfg(feature = "team-execution-product")]
    #[test]
    fn product_team_prior_queued_and_armed_recovery_never_replays() {
        for armed in [false, true] {
            let scratch = Scratch::new();
            let (actor, binding, arm) = staged_team_arm_queue(&scratch);
            let scope = binding.task.scope;
            let revision = if armed {
                let receipt = actor.team_arm_fixture(6, arm).unwrap();
                assert!(matches!(receipt.intent, Some(Intent::Launch { .. })));
                receipt.revision
            } else {
                6
            };
            assert!(
                actor
                    .prior_team_candidates(scope, revision)
                    .unwrap()
                    .is_empty()
            );
            actor.shutdown().unwrap();
            let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
            let prior = actor.prior_team_candidates(scope, revision).unwrap();
            assert_eq!(prior.len(), 1);
            assert_eq!(prior[0].binding, binding);
            assert!(
                actor
                    .reconcile_prior_team(scope, revision - 1, binding.task.task, binding.key)
                    .is_err()
            );
            let done = actor
                .reconcile_prior_team(scope, revision, binding.task.task, binding.key)
                .unwrap();
            assert_eq!(done.revision, revision + 1);
            assert!(done.intent.is_none());
            let closed = actor
                .read_team_execution(scope, done.revision, binding.task.task)
                .unwrap()
                .unwrap();
            assert_eq!(closed.run.phase, RunPhase::Closed);
            assert!(closed.result.is_none());
            assert_eq!(
                closed.termination,
                if armed {
                    Some(ModelEndReason::RemoteOutcomeUnknown)
                } else {
                    None
                }
            );
            assert!(
                actor
                    .prior_team_candidates(scope, done.revision)
                    .unwrap()
                    .is_empty()
            );
            assert!(
                actor
                    .reconcile_prior_team(scope, done.revision, binding.task.task, binding.key)
                    .is_err()
            );
            actor.shutdown().unwrap();
        }
    }
    #[cfg(feature = "team-execution-product")]
    #[test]
    fn actual_team_member_profile_binding_is_local_versioned_and_reopens() {
        use pixh_team::{MemberKind, Scope};
        let scratch = Scratch::new();
        let scope = Scope {
            workspace: wid(1),
            epoch: epoch(1),
        };
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor
            .create_workspace(0, wid(1), epoch(1), "Desk", 2)
            .unwrap();
        actor.select_workspace(1, Some(wid(1))).unwrap();
        actor.enable_team_catalog(2).unwrap();
        let member = actor
            .mutate_team(
                scope,
                2,
                TeamAction::CreateMember {
                    kind: MemberKind::AgentSeat,
                    name: "Fixture seat".into(),
                    role_label: "Reviewer".into(),
                },
            )
            .unwrap()
            .snapshot
            .members[0]
            .clone();
        assert!(
            !actor
                .team_execution_setup_state()
                .unwrap()
                .execution_storage
        );
        assert!(actor.enable_team_execution(2).is_err());
        let setup = actor.enable_team_execution(3).unwrap();
        assert!(setup.execution_storage && setup.execution_enabled && !setup.runtime_enabled);
        assert_eq!(setup.revision, 3);
        actor.enable_model_runtime(3).unwrap();
        let metadata = ApprovedProviderMetadata::confirmed_by_host(
            "https://example.org/v1/chat/completions",
            "fixture-model",
            ProfileMode::Anonymous,
        )
        .unwrap();
        let created = actor.create_provider_profile(0, metadata).unwrap();
        let expected = TeamMemberProfileRequest {
            scope,
            expected_revision: 3,
            member: member.id,
            member_revision: member.config_revision,
            expected_binding_revision: None,
            provider_catalog_revision: created.catalog_revision,
            profile: created.version,
        };
        assert!(actor.preview_team_member_profile(expected).is_err()); // disabled row
        let enabled = actor
            .set_provider_profile_state(
                created.catalog_revision,
                created.version,
                ProfileState::Enabled,
            )
            .unwrap();
        let request = TeamMemberProfileRequest {
            provider_catalog_revision: enabled.catalog_revision,
            profile: enabled.version,
            ..expected
        };
        let preview = actor.preview_team_member_profile(request).unwrap();
        assert_eq!(preview.model, "fixture-model");
        assert_eq!(
            preview.destination,
            "https://example.org/v1/chat/completions"
        );
        let mut forged = preview.clone();
        forged.model = "foreign-model".into();
        assert!(actor.bind_team_member_profile(forged).is_err());
        let (receipt, binding) = actor.bind_team_member_profile(preview.clone()).unwrap();
        assert_eq!(receipt.revision, 4);
        assert!(receipt.intent.is_none());
        assert_eq!(binding.profile, enabled.version);
        assert_eq!(
            actor.team_member_profiles(scope, 4).unwrap(),
            vec![binding.clone()]
        );
        assert!(actor.bind_team_member_profile(preview).is_err());
        assert!(actor.snapshot().unwrap().runs.is_empty());
        actor.shutdown().unwrap();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let reopened = actor.team_execution_setup_state().unwrap();
        assert!(
            reopened.execution_storage && !reopened.execution_enabled && !reopened.runtime_enabled
        );
        assert!(actor.team_member_profiles(scope, 4).is_err());
        actor.enable_team_catalog(4).unwrap();
        actor.enable_team_execution(4).unwrap();
        assert_eq!(actor.team_member_profiles(scope, 4).unwrap(), vec![binding]);
        actor.shutdown().unwrap();
        let store = scratch.store();
        assert_eq!(schema_version(&store.conn).unwrap(), TEAM_QUEUE_VERSION);
        assert!(
            store
                .profile
                .root()
                .join(PRE_TEAM_QUEUE_V4_BACKUP)
                .is_file()
        );
    }

    #[cfg(feature = "tool-execution-rehearsal")]
    fn tool_fixture_wire() -> Vec<u8> {
        br#"{"id":"tool-1","type":"function","function":{"name":"fixture_metadata","arguments":"{\"field\":\"summary\"}"}}"#.to_vec()
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    fn setup_tool_fixture_actor(scratch: &Scratch, from_v5: bool) -> CatalogActor {
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert_eq!(
            actor
                .create_workspace(0, wid(1), epoch(1), "Fixture", 4)
                .unwrap(),
            1
        );
        assert_eq!(actor.select_workspace(1, Some(wid(1))).unwrap(), 2);
        actor.enable_team_catalog(2).unwrap();
        if from_v5 {
            actor.enable_team_queue_fixture(2).unwrap();
        }
        assert!(
            actor
                .enable_tool_fixture(2, SyntheticFixtureDecision::Deny)
                .is_err()
        );
        actor
            .enable_tool_fixture(2, SyntheticFixtureDecision::Approve)
            .unwrap();
        actor
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    #[test]
    fn private_tool_fixture_real_commit_body_close_and_cold_exact_readback() {
        use pixh_tool_broker::durable::End;
        for from_v5 in [false, true] {
            let scratch = Scratch::new();
            let actor = setup_tool_fixture_actor(&scratch, from_v5);
            assert!(
                actor
                    .run_tool_fixture(
                        2,
                        wid(1),
                        epoch(1),
                        tool_fixture_wire(),
                        SyntheticFixtureDecision::Deny
                    )
                    .is_err()
            );
            assert!(
                actor
                    .run_tool_fixture(
                        2,
                        wid(1),
                        epoch(1),
                        b"bad".to_vec(),
                        SyntheticFixtureDecision::Approve
                    )
                    .is_err()
            );
            assert_eq!(actor.snapshot().unwrap().revision, 2);
            let read = actor
                .run_tool_fixture(
                    2,
                    wid(1),
                    epoch(1),
                    tool_fixture_wire(),
                    SyntheticFixtureDecision::Approve,
                )
                .unwrap();
            assert_eq!(read.revision, 7);
            assert_eq!(read.run.phase, RunPhase::Closed);
            assert!(read.run.result_id.is_none());
            assert!(matches!(read.end, Some(End::Completed(_))));
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(read.body.as_ref().unwrap()).unwrap(),
                serde_json::json!({"field":"summary","value":tool_fixture::FIXTURE_SUMMARY})
            );
            assert!(
                actor
                    .run_tool_fixture(
                        2,
                        wid(1),
                        epoch(1),
                        tool_fixture_wire(),
                        SyntheticFixtureDecision::Approve
                    )
                    .is_err()
            );
            actor.shutdown().unwrap();
            let store = scratch.store();
            assert_eq!(schema_version(&store.conn).unwrap(), TOOL_FIXTURE_VERSION);
            let backup = store.profile.root().join(if from_v5 {
                PRE_TOOL_FIXTURE_V5_BACKUP
            } else {
                PRE_TOOL_FIXTURE_V4_BACKUP
            });
            assert!(backup.is_file());
            let backup =
                Connection::open_with_flags(backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_eq!(
                schema_version(&backup).unwrap(),
                if from_v5 {
                    TEAM_QUEUE_VERSION
                } else {
                    TEAM_VERSION
                }
            );
            assert_eq!(metadata(&backup).unwrap().revision, 2);
            drop(backup);
            let tags: Vec<u8> = store
                .conn
                .prepare("SELECT payload FROM request_journal ORDER BY seq")
                .unwrap()
                .query_map([], |r| r.get::<_, Vec<u8>>(0))
                .unwrap()
                .map(|v| v.unwrap()[0])
                .collect();
            assert_eq!(tags, [1, 2, 18, 19, 20, 21, 22]);
            assert_eq!(
                store
                    .conn
                    .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                1
            );
            assert!(store.state.desks[&wid(1)].models.is_empty());
            drop(store);
            let reopened =
                CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
            assert_eq!(
                reopened
                    .read_tool_fixture(7, read.run.key, "tool-1".into())
                    .unwrap(),
                read
            );
            assert!(
                reopened
                    .recover_tool_fixture(7, read.run.key, SyntheticFixtureDecision::Approve)
                    .is_err()
            );
            reopened.shutdown().unwrap();
        }
    }
    #[cfg(feature = "tool-execution-rehearsal")]
    #[test]
    fn private_tool_fixture_before_after_read_fault_cold_unknown_no_replay() {
        use pixh_tool_broker::durable::End;
        for after in [false, true] {
            let scratch = Scratch::new();
            let actor = setup_tool_fixture_actor(&scratch, false);
            assert!(matches!(
                actor.tool_fixture_fault(2, wid(1), epoch(1), tool_fixture_wire(), after),
                Err(StoreError::OutcomeUnknown)
            ));
            assert_eq!(actor.snapshot().unwrap().revision, 5);
            let key = RunKey {
                workspace: wid(1),
                epoch: epoch(1),
                run: RunId::new(1).unwrap(),
            };
            let read = actor.read_tool_fixture(5, key, "tool-1".into()).unwrap();
            assert_eq!(read.end, None);
            assert!(read.body.is_none());
            assert!(
                actor
                    .run_tool_fixture(
                        5,
                        wid(1),
                        epoch(1),
                        tool_fixture_wire(),
                        SyntheticFixtureDecision::Approve
                    )
                    .is_err()
            );
            assert!(
                actor
                    .recover_tool_fixture(5, key, SyntheticFixtureDecision::Approve)
                    .is_err()
            );
            actor.shutdown().unwrap();
            let reopened =
                CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
            assert_eq!(
                reopened.read_tool_fixture(5, key, "tool-1".into()).unwrap(),
                read
            );
            assert!(
                reopened
                    .recover_tool_fixture(5, key, SyntheticFixtureDecision::Deny)
                    .is_err()
            );
            assert!(
                reopened
                    .run_tool_fixture(
                        5,
                        wid(1),
                        epoch(1),
                        tool_fixture_wire(),
                        SyntheticFixtureDecision::Approve
                    )
                    .is_err()
            );
            assert_eq!(
                reopened
                    .recover_tool_fixture(5, key, SyntheticFixtureDecision::Approve)
                    .unwrap(),
                7
            );
            let result = reopened.read_tool_fixture(7, key, "tool-1".into()).unwrap();
            assert_eq!(result.end, Some(End::Unknown));
            assert!(result.body.is_none());
            assert_eq!(result.run.phase, RunPhase::Closed);
            assert_eq!(result.admission_sha256, read.admission_sha256);
            assert!(
                reopened
                    .recover_tool_fixture(7, key, SyntheticFixtureDecision::Approve)
                    .is_err()
            );
            reopened.shutdown().unwrap();
            let store = scratch.store();
            assert_eq!(
                store
                    .conn
                    .query_row("SELECT count(*) FROM transcript_body", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
    }
}

#[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
mod project_fixture_custody;
#[cfg(all(target_os = "linux", feature = "project-continuation-e2e-rehearsal"))]
pub use service::{
    ConsumedProjectDisclosureFixture, FreshProjectDisclosureArm, ProjectContinuationFixtureOutcome,
    ProjectContinuationLocalStep, ProjectContinuationTerminal, ProjectDisclosureFixtureChallenge,
    ProjectDisclosureFixtureDecision, ProjectDisclosureFixtureStep, ProjectDisclosureFixtureTicket,
};
#[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
pub use service::{
    ConsumedProjectInitialArm, FreshProjectInitialArm, PrivateProjectFixtureRuntimeLease,
    PrivateProjectFixtureSetup, PrivateProjectInitialFixture, ProjectInitialFixtureOutcome,
    ProjectInitialFixtureTicket,
};
#[cfg(all(target_os = "linux", feature = "project-local-read-e2e-rehearsal"))]
pub use service::{
    ProjectLocalFixtureChallenge, ProjectLocalFixtureDecision, ProjectLocalReadOutcome,
};
#[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
mod project_recovery;
#[cfg(all(target_os = "linux", feature = "project-storage-project-recovery"))]
pub use project_recovery::{
    ProjectRecoveryCandidate, ProjectRecoveryCloseApproval, ProjectRecoveryClosePreview,
    ProjectRecoveryPreview, ProjectRecoveryReceipt, ProjectRecoverySession, ProjectRecoveryStage,
};

#[cfg(feature = "project-tool-product")]
mod project_prior;
#[cfg(feature = "project-tool-product")]
mod project_queue;
#[cfg(feature = "project-tool-product")]
mod project_steps;
#[cfg(any(test, feature = "team-execution-rehearsal"))]
mod team_dispatch;
#[cfg(feature = "tool-execution-rehearsal")]
mod tool_fixture;
#[cfg(any(test, feature = "team-execution-rehearsal"))]
pub use team_dispatch::{
    ArmRecord as TeamArmRecord, Binding as TeamExecutionBinding,
    ExecutionReadback as TeamExecutionReadback, FencedTarget as TeamFencedTarget,
    Settlement as TeamSettlement, TaskExpectation as TeamTaskExpectation, TeamRequestContext,
    TeamResult, request_context_digest as team_request_context_digest, team_request_context,
};

#[cfg(feature = "team-execution-product")]
mod team_member_profile;
#[cfg(feature = "team-execution-product")]
pub use team_member_profile::TeamMemberProfileBinding;

#[cfg(feature = "team-execution-product")]
pub use service::{TeamExecutionSetupState, TeamMemberProfilePreview, TeamMemberProfileRequest};
#[cfg(feature = "team-profile-set-mixed-wave")]
pub use service::{TeamMixedWaveAdmission, TeamMixedWavePollWitness};
#[cfg(feature = "team-execution-wave-rehearsal")]
pub use service::{TeamWaveAdmission, TeamWaveArm, TeamWaveDispatchTicket, TeamWaveEntry};
