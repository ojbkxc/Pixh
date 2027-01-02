//! Explicit native profile metadata only. This feature neither activates a
//! model nor stores a credential. The sole catalog owner supplies its already
//! held HostProfile lease and reconstructed historical model bindings.
use super::*;
use pixh_provider::{registry::ModelId, transport::Endpoint};
use std::sync::Arc;
use url::Url;
mod protocol_v2;
#[cfg(feature = "team-profile-set-activation")]
pub(crate) mod team_activation;
pub use protocol_v2::{
    ApprovedAnthropicMetadata, ProtocolMigrationPlan, ProtocolMigrationReceipt,
    ProtocolProviderMetadata, ProtocolProviderSnapshot, ProtocolProviderSummary,
    ProviderCredentialPolicy, ProviderProtocol,
};
use protocol_v2::{
    MetadataSchema, SCHEMA_V2, credential_code, decode_pair, legacy_mode, legacy_policy,
    protocol_code, validate_protocol_row, verified_backup,
};

const NAME: &str = "provider-profiles-v1.sqlite3";
const APP: i64 = 0x50495850;
const SCHEMA: i64 = 1;
const MAX_ACTIVE: usize = 64;
const MAX_ROWS: usize = 4096;
const PROFILE_META: &str = "CREATE TABLE provider_meta (singleton INTEGER PRIMARY KEY CHECK(singleton=1), revision INTEGER NOT NULL CHECK(revision>=0), legacy_floor INTEGER NOT NULL CHECK(legacy_floor>=0), high_water INTEGER NOT NULL CHECK(high_water>=legacy_floor), digest BLOB NOT NULL CHECK(length(digest)=32)) STRICT";
const PROFILE_ROWS: &str = "CREATE TABLE provider_profiles (id INTEGER PRIMARY KEY CHECK(id>0), revision INTEGER NOT NULL CHECK(revision>0), state INTEGER NOT NULL CHECK(state IN (1,2,3)), mode INTEGER NOT NULL CHECK(mode IN (1,2)), destination TEXT, model TEXT NOT NULL CHECK(length(model)>0 AND length(model)<=128), CHECK((state=3 AND destination IS NULL) OR (state!=3 AND destination IS NOT NULL))) STRICT";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileMode {
    Anonymous,
    BearerRequired,
}
impl ProfileMode {
    fn code(self) -> i64 {
        match self {
            Self::Anonymous => 1,
            Self::BearerRequired => 2,
        }
    }
    fn decode(n: i64) -> Result<Self, StoreError> {
        match n {
            1 => Ok(Self::Anonymous),
            2 => Ok(Self::BearerRequired),
            _ => Err(StoreError::CorruptState),
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileState {
    Enabled,
    Disabled,
    Removed,
}
impl ProfileState {
    fn code(self) -> i64 {
        match self {
            Self::Enabled => 1,
            Self::Disabled => 2,
            Self::Removed => 3,
        }
    }
    fn decode(n: i64) -> Result<Self, StoreError> {
        match n {
            1 => Ok(Self::Enabled),
            2 => Ok(Self::Disabled),
            3 => Ok(Self::Removed),
            _ => Err(StoreError::CorruptState),
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProviderVersion {
    pub id: u64,
    pub revision: u64,
}
/// Non-secret eligibility of the exact saved route, not proof of active
/// native consent or credential custody. Old/ineligible rows fail closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderTransport {
    PublicHttps,
    LocalLoopbackAnonymous,
    Unavailable,
}
impl ProviderTransport {
    fn from_metadata(destination: Option<&str>, mode: ProfileMode) -> Self {
        let Some(destination) = destination else {
            return Self::Unavailable;
        };
        if Endpoint::https(destination).is_ok() {
            Self::PublicHttps
        } else if mode == ProfileMode::Anonymous && Endpoint::local_model_http(destination).is_ok()
        {
            Self::LocalLoopbackAnonymous
        } else {
            Self::Unavailable
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderSummary {
    pub version: ProviderVersion,
    pub state: ProfileState,
    pub mode: ProfileMode,
    pub model: String,
    pub transport: ProviderTransport,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProviderCommit {
    pub catalog_revision: u64,
    pub version: ProviderVersion,
    pub state: ProfileState,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderSnapshot {
    pub revision: u64,
    pub profiles: Vec<ProviderSummary>,
}

/// Native-only immutable configured metadata. No key, credential status,
/// arbitrary headers, user path, or network invocation. No Debug/Serialize.
/// The destination path can itself be private, and must not include a key.
/// Never marshal this object to the renderer or log its destination.
pub struct ApprovedProviderMetadata {
    destination: String,
    model: String,
    mode: ProfileMode,
}
impl ApprovedProviderMetadata {
    /// Native trusted host attests actual user approval of these precise
    /// non-secret parameters. This parses only; no DNS or network request.
    pub fn confirmed_by_host(
        destination: &str,
        model: &str,
        mode: ProfileMode,
    ) -> Result<Self, StoreError> {
        validate_model(model)?;
        validate_destination(destination)?;
        Ok(Self {
            destination: destination.to_owned(),
            model: model.to_owned(),
            mode,
        })
    }
    /// Separate trusted native local-mode constructor. Existing historical
    /// rows remain byte-compatible; the product host must explicitly review
    /// a local choice on creation and each activation. No key is stored.
    pub fn confirmed_local_anonymous_by_host(
        destination: &str,
        model: &str,
    ) -> Result<Self, StoreError> {
        Endpoint::local_model_http(destination).map_err(|_| StoreError::InvalidInput)?;
        Self::confirmed_by_host(destination, model, ProfileMode::Anonymous)
    }
    /// Non-authorizing eligibility of exact readback for explicit local
    /// activation. Historical fixture rows with a key, alias or noncanonical
    /// route cannot be promoted to product local-mode authority.
    /// Non-authorizing classification of actor-owned exact metadata. A
    /// positive class only permits trusted native review, never execution.
    pub fn transport_eligibility(&self) -> ProviderTransport {
        ProviderTransport::from_metadata(Some(&self.destination), self.mode)
    }
    pub fn matches_local_anonymous(&self) -> bool {
        self.mode == ProfileMode::Anonymous && Endpoint::local_model_http(&self.destination).is_ok()
    }
    pub fn destination(&self) -> &str {
        &self.destination
    }
    pub fn model(&self) -> &str {
        &self.model
    }
    pub fn mode(&self) -> ProfileMode {
        self.mode
    }
    /// This legacy activation metadata is constructed only for the OpenAI
    /// protocol. Typed v2 Anthropic rows cannot pass enabled_metadata_from.
    pub fn protocol(&self) -> ProviderProtocol {
        ProviderProtocol::OpenAiChatCompletions
    }
}
fn validate_model(model: &str) -> Result<(), StoreError> {
    ModelId::new(model).map_err(|_| StoreError::InvalidInput)?;
    // Durable ModelSelection grammar is narrower than provider grammar;
    // both must agree before persistent admission.
    ModelSelection {
        profile_id: 1,
        profile_revision: 1,
        model: model.to_owned(),
        context_sha256: [0; 32],
    }
    .validate()
}
fn validate_destination(destination: &str) -> Result<(), StoreError> {
    // Same exact URL implementation and endpoint admission as transport.
    // Persist only the canonical representation reviewed by native host.
    if destination.len() > 4096 {
        return Err(StoreError::InvalidInput);
    }
    let parsed = Url::parse(destination).map_err(|_| StoreError::InvalidInput)?;
    if parsed.as_str() != destination {
        return Err(StoreError::InvalidInput);
    }
    match parsed.scheme() {
        "https" => Endpoint::https(destination),
        "http" => Endpoint::loopback_http(destination),
        _ => return Err(StoreError::InvalidInput),
    }
    .map_err(|_| StoreError::InvalidInput)?;
    Ok(())
}
#[derive(Clone, Eq, PartialEq)]
struct Row {
    summary: ProtocolProviderSummary,
    destination: Option<String>,
}
#[derive(Clone, Eq, PartialEq)]
struct State {
    schema: MetadataSchema,
    revision: u64,
    legacy_floor: u64,
    high_water: u64,
    rows: Vec<Row>,
}
impl State {
    fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        match self.schema {
            MetadataSchema::V1 => hash.update(b"PIXH-provider-metadata-v1\0"),
            MetadataSchema::V2 => hash.update(b"PIXH-provider-metadata-v2\0"),
        }
        for n in [
            self.revision,
            self.legacy_floor,
            self.high_water,
            self.rows.len() as u64,
        ] {
            hash.update(n.to_le_bytes());
        }
        for row in &self.rows {
            let s = &row.summary;
            if self.schema == MetadataSchema::V2 {
                hash.update((protocol_code(s.protocol) as u64).to_le_bytes());
            }
            for n in [
                s.version.id,
                s.version.revision,
                s.state.code() as u64,
                credential_code(s.credential_policy) as u64,
                s.model.len() as u64,
            ] {
                hash.update(n.to_le_bytes());
            }
            hash.update(s.model.as_bytes());
            match &row.destination {
                Some(value) => {
                    hash.update([1]);
                    hash.update((value.len() as u64).to_le_bytes());
                    hash.update(value.as_bytes());
                }
                None => hash.update([0]),
            }
        }
        hash.finalize().into()
    }
    fn validate(&self, history: &Catalog) -> Result<(), StoreError> {
        if self.revision > MAX_REV
            || self.high_water > MAX_REV
            || self.legacy_floor > self.high_water
            || self.rows.len() > MAX_ROWS
            || self.high_water - self.legacy_floor != self.rows.len() as u64
            || self
                .rows
                .iter()
                .filter(|r| r.summary.state != ProfileState::Removed)
                .count()
                > MAX_ACTIVE
        {
            return Err(StoreError::CorruptState);
        }
        let mut revision = 0u64;
        for (index, row) in self.rows.iter().enumerate() {
            let s = &row.summary;
            if s.version.id != self.legacy_floor + index as u64 + 1
                || s.version.revision == 0
                || s.version.revision > MAX_REV
            {
                return Err(StoreError::CorruptState);
            }
            revision = revision
                .checked_add(s.version.revision)
                .ok_or(StoreError::CorruptState)?;
            validate_model(&s.model).map_err(|_| StoreError::CorruptState)?;
            validate_protocol_row(self.schema, s, row.destination.as_deref())
                .map_err(|_| StoreError::CorruptState)?;
            match (s.state, &row.destination) {
                (ProfileState::Removed, None) => {}
                (ProfileState::Enabled | ProfileState::Disabled, Some(dest)) => {
                    validate_destination(dest).map_err(|_| StoreError::CorruptState)?
                }
                _ => return Err(StoreError::CorruptState),
            }
        }
        if revision != self.revision {
            return Err(StoreError::CorruptState);
        }
        // A profile DB from an older backup must not silently reallocate an
        // ID already present in the authoritative durable model history.
        for desk in history.desks.values() {
            for binding in desk.models.values() {
                let selection = &binding.selection;
                #[cfg(feature = "provider-protocol-journal")]
                let protocol = desk.protocol_models.get(&binding.key.run);
                #[cfg(feature = "provider-protocol-journal")]
                if let Some(protocol) = protocol
                    && (self.schema != MetadataSchema::V2
                        || selection.profile_id <= self.legacy_floor
                        || self.revision < protocol.provider_catalog_revision)
                {
                    return Err(StoreError::CorruptState);
                }
                if selection.profile_id <= self.legacy_floor {
                    continue;
                }
                let index = selection
                    .profile_id
                    .checked_sub(self.legacy_floor + 1)
                    .and_then(|i| usize::try_from(i).ok())
                    .ok_or(StoreError::CorruptState)?;
                let row = self.rows.get(index).ok_or(StoreError::CorruptState)?;
                let s = &row.summary;
                #[cfg(feature = "provider-protocol-journal")]
                let expected_protocol =
                    protocol.map_or(ProviderProtocol::OpenAiChatCompletions, |p| p.protocol());
                #[cfg(not(feature = "provider-protocol-journal"))]
                let expected_protocol = ProviderProtocol::OpenAiChatCompletions;
                if s.protocol != expected_protocol
                    || s.version.id != selection.profile_id
                    || s.model != selection.model
                    || s.version.revision < selection.profile_revision
                {
                    return Err(StoreError::CorruptState);
                }
                #[cfg(feature = "provider-protocol-journal")]
                if let Some(protocol) = protocol {
                    use pixh_provider::registry::{
                        ProfileId, ProfileVersion, protocol::ProfileDraft,
                    };
                    if s.credential_policy != protocol.credential_policy() {
                        return Err(StoreError::CorruptState);
                    }
                    // The durable metadata row is immutable except for its
                    // generation/status or removal. A still-retained route
                    // must match the historically approved generation hash.
                    if let Some(destination) = &row.destination {
                        let version = ProfileVersion::new(
                            ProfileId::from_raw(selection.profile_id)
                                .map_err(|_| StoreError::CorruptState)?,
                            selection.profile_revision,
                        )
                        .map_err(|_| StoreError::CorruptState)?;
                        let profile = ProfileDraft::https(
                            protocol.protocol(),
                            destination,
                            &selection.model,
                            protocol.credential_policy(),
                        )
                        .map_err(|_| StoreError::CorruptState)?
                        .bind_after_native_approval(version)
                        .map_err(|_| StoreError::CorruptState)?;
                        if profile.binding_sha256() != protocol.route_sha256 {
                            return Err(StoreError::CorruptState);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
fn history_floor(history: &Catalog) -> Result<u64, StoreError> {
    let mut highest = 0;
    for desk in history.desks.values() {
        for binding in desk.models.values() {
            // Do not establish a new persistent identity namespace across an
            // unresolved historical remote outcome.
            if desk.workspace.get(binding.key)?.phase != RunPhase::Closed {
                return Err(StoreError::Unavailable);
            }
            highest = highest.max(binding.selection.profile_id);
        }
    }
    if highest > MAX_REV {
        return Err(StoreError::Bound);
    }
    Ok(highest)
}
fn check_paths(root: &Path) -> Result<bool, StoreError> {
    let journal = check_file(&root.join(format!("{NAME}-journal")), true)?;
    for suffix in ["-wal", "-shm"] {
        if check_file(&root.join(format!("{NAME}{suffix}")), true)? {
            return Err(StoreError::UnsafeStore);
        }
    }
    let exists = check_file(&root.join(NAME), true)?;
    if journal && !exists {
        return Err(StoreError::UnsafeStore);
    }
    Ok(exists)
}
fn checked_schema(conn: &Connection) -> Result<MetadataSchema, StoreError> {
    let app: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let schema = match version {
        SCHEMA => MetadataSchema::V1,
        SCHEMA_V2 => MetadataSchema::V2,
        _ => return Err(StoreError::UnsupportedSchema),
    };
    let expected = vec![
        (
            "table".to_owned(),
            "provider_meta".to_owned(),
            PROFILE_META.to_owned(),
        ),
        (
            "table".to_owned(),
            "provider_profiles".to_owned(),
            schema.rows_sql().to_owned(),
        ),
    ];
    if app != APP || schema_objects(conn)? != expected {
        return Err(StoreError::UnsupportedSchema);
    }
    Ok(schema)
}
fn read_state(conn: &Connection, history: &Catalog) -> Result<State, StoreError> {
    let schema = checked_schema(conn)?;
    let (revision, floor, high, digest): (i64, i64, i64, Vec<u8>) = conn.query_row(
        "SELECT revision,legacy_floor,high_water,digest FROM provider_meta WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM provider_meta", [], |r| r.get(0))?;
    if count != 1 {
        return Err(StoreError::CorruptState);
    }
    let mut state = State {
        schema,
        revision: unsigned(revision)?,
        legacy_floor: unsigned(floor)?,
        high_water: unsigned(high)?,
        rows: Vec::new(),
    };
    let query = match schema {
        MetadataSchema::V1 => {
            "SELECT id,revision,state,mode,destination,model,1 FROM provider_profiles ORDER BY id"
        }
        MetadataSchema::V2 => {
            "SELECT id,revision,state,mode,destination,model,protocol FROM provider_profiles ORDER BY id"
        }
    };
    let mut statement = conn.prepare(query)?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        if state.rows.len() >= MAX_ROWS {
            return Err(StoreError::Bound);
        }
        let (protocol, credential_policy) = decode_pair(row.get(6)?, row.get(3)?)?;
        state.rows.push(Row {
            summary: ProtocolProviderSummary {
                version: ProviderVersion {
                    id: unsigned(row.get(0)?)?,
                    revision: unsigned(row.get(1)?)?,
                },
                state: ProfileState::decode(row.get(2)?)?,
                protocol,
                credential_policy,
                model: row.get(5)?,
            },
            destination: row.get(4)?,
        });
    }
    state.validate(history)?;
    if digest.as_slice() != state.digest() {
        return Err(StoreError::CorruptState);
    }
    Ok(state)
}
fn configure(conn: &Connection) -> Result<(), StoreError> {
    conn.busy_timeout(Duration::from_millis(500))?;
    let journal: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    if !journal.eq_ignore_ascii_case("delete") {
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
    if max != actual {
        return Err(StoreError::Bound);
    }
    Ok(())
}
/// Exclusive adapter borrowing the existing native CatalogStore owner. This
/// prevents an independently opened profile DB or concurrent actor mutation
/// while the adapter is alive. Only explicit authorized HostService opening
/// can construct this type; ordinary catalog open does not touch this file.
pub struct ProviderCatalog<'a> {
    owner: &'a mut CatalogStore,
    conn: Connection,
    poisoned: bool,
    migration_authority: Arc<()>,
}
impl<'a> ProviderCatalog<'a> {
    pub(super) fn open(owner: &'a mut CatalogStore) -> Result<Self, StoreError> {
        Self::open_with_creation(owner, true)
    }

    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    pub(super) fn open_existing_project_metadata(
        owner: &'a mut CatalogStore,
    ) -> Result<Self, StoreError> {
        Self::open_with_creation(owner, false)
    }

    fn open_with_creation(
        owner: &'a mut CatalogStore,
        permit_creation: bool,
    ) -> Result<Self, StoreError> {
        owner.available()?;
        owner.write_mode()?;
        let floor = history_floor(&owner.state)?;
        let root = owner.profile.root();
        let present = check_paths(root)?;
        #[cfg(feature = "provider-protocol-journal")]
        if !present && owner.protocol_worker_claim.is_some() {
            return Err(StoreError::CorruptState);
        }
        #[cfg(feature = "team-profile-set-activation")]
        if !present && owner.team_profile_set_lock {
            return Err(StoreError::CorruptState);
        }
        if !present && !permit_creation {
            return Err(StoreError::Unavailable);
        }
        #[cfg(feature = "provider-protocol-journal")]
        if !present
            && owner
                .state
                .desks
                .values()
                .any(|desk| !desk.protocol_models.is_empty())
        {
            // An existing typed admission cannot be reassigned to a freshly
            // allocated metadata DB or hidden in a new legacy floor.
            return Err(StoreError::CorruptState);
        }
        if !present {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let file = opts.open(root.join(NAME))?;
            file.sync_all()?;
            #[cfg(unix)]
            std::fs::File::open(root)?.sync_all()?;
        }
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if !permit_creation {
            flags |= OpenFlags::SQLITE_OPEN_NOFOLLOW;
        }
        // No SQLITE_OPEN_CREATE. Even if the existing file disappears,
        // reopening a historical project never allocates an identity DB.
        let mut conn = Connection::open_with_flags(root.join(NAME), flags)?;
        let app: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let empty = app == 0 && version == 0 && schema_objects(&conn)?.is_empty();
        if present {
            checked_schema(&conn)?;
        } else if !empty {
            return Err(StoreError::UnsupportedSchema);
        }
        // Existing empty/unknown files may represent interrupted creation or
        // damage. Preserve them and require explicit recovery, never silently
        // reset a previously allocated identity namespace.
        configure(&conn)?;
        if !present {
            let state = State {
                schema: MetadataSchema::V1,
                revision: 0,
                legacy_floor: floor,
                high_water: floor,
                rows: Vec::new(),
            };
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(PROFILE_META, [])?;
            tx.execute(PROFILE_ROWS, [])?;
            tx.execute(
                "INSERT INTO provider_meta VALUES(1,0,?1,?1,?2)",
                params![floor as i64, &state.digest()[..]],
            )?;
            tx.pragma_update(None, "application_id", APP)?;
            tx.pragma_update(None, "user_version", SCHEMA)?;
            tx.commit().map_err(|_| StoreError::OutcomeUnknown)?;
        }
        check_health(&conn)?;
        read_state(&conn, &owner.state)?;
        if !check_paths(root)? {
            return Err(StoreError::UnsafeStore);
        }
        Ok(Self {
            owner,
            conn,
            poisoned: false,
            migration_authority: Arc::new(()),
        })
    }
    fn current(&mut self) -> Result<State, StoreError> {
        self.owner.write_mode()?;
        if self.poisoned {
            return Err(StoreError::Unavailable);
        }
        if let Err(error) = check_paths(self.owner.profile.root()).and_then(|found| {
            if found {
                Ok(())
            } else {
                Err(StoreError::UnsafeStore)
            }
        }) {
            self.poisoned = true;
            return Err(error);
        }
        read_state(&self.conn, &self.owner.state)
    }
    pub fn snapshot(&mut self) -> Result<ProviderSnapshot, StoreError> {
        Ok(Self::legacy_snapshot(self.current()?))
    }
    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    pub(super) fn read_existing_project_snapshot(
        owner: &CatalogStore,
    ) -> Result<ProviderSnapshot, StoreError> {
        let state = Self::read_existing_state(owner)?.ok_or(StoreError::Unavailable)?;
        Ok(Self::legacy_snapshot(state))
    }
    fn legacy_snapshot(state: State) -> ProviderSnapshot {
        ProviderSnapshot {
            revision: state.revision,
            // Legacy renderer/runtime must never see a new protocol as a
            // usable OpenAI profile. Catalog revision still covers all rows.
            profiles: state
                .rows
                .into_iter()
                .filter_map(|r| r.summary.legacy(r.destination.as_deref()))
                .collect(),
        }
    }
    pub fn protocol_snapshot(&mut self) -> Result<ProtocolProviderSnapshot, StoreError> {
        let state = self.current()?;
        Ok(ProtocolProviderSnapshot {
            schema_version: state.schema.sql_version() as u8,
            revision: state.revision,
            profiles: state.rows.into_iter().map(|r| r.summary).collect(),
        })
    }

    /// Exact native-only metadata for configuration review. Disabled is
    /// explicitly distinguishable and cannot activate the current worker.
    pub fn protocol_metadata(
        &mut self,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ProtocolProviderMetadata, StoreError> {
        let state = self.current()?;
        if state.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        let row = state
            .rows
            .into_iter()
            .find(|r| r.summary.version.id == version.id)
            .ok_or(StoreError::InvalidInput)?;
        if row.summary.version != version {
            return Err(StoreError::RevisionConflict);
        }
        if row.summary.state == ProfileState::Removed {
            return Err(StoreError::InvalidInput);
        }
        Ok(ProtocolProviderMetadata {
            catalog_revision: expected,
            summary: row.summary,
            destination: row.destination.ok_or(StoreError::CorruptState)?,
        })
    }

    /// No automatic migration. Native owner must review this exact, scoped
    /// v1 state; this adapter keeps its exclusive CatalogStore lease.
    pub fn protocol_migration_plan(&mut self) -> Result<ProtocolMigrationPlan, StoreError> {
        if self.owner.write_mode()?.initial_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        history_floor(&self.owner.state)?;
        let state = self.current()?;
        if state.schema != MetadataSchema::V1 {
            return Err(StoreError::InvalidInput);
        }
        Ok(ProtocolMigrationPlan {
            authority: Arc::clone(&self.migration_authority),
            revision: state.revision,
            profile_count: state.rows.len(),
            before_sha256: state.digest(),
        })
    }

    /// Trusted native approval only, not renderer IPC. Same database and IDs;
    /// copy exact verified v1 backup before any schema page is changed.
    pub fn migrate_protocol_metadata_after_host_approval(
        &mut self,
        plan: ProtocolMigrationPlan,
    ) -> Result<ProtocolMigrationReceipt, StoreError> {
        #[cfg(feature = "team-profile-set-activation")]
        if self.owner.team_profile_set_lock {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(feature = "provider-protocol-journal")]
        if self.owner.protocol_worker_claim.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if self.owner.write_mode()?.initial_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if !Arc::ptr_eq(&plan.authority, &self.migration_authority) {
            return Err(StoreError::Unauthorized);
        }
        history_floor(&self.owner.state)?;
        let before = self.current()?;
        if before.schema != MetadataSchema::V1
            || before.revision != plan.revision
            || before.rows.len() != plan.profile_count
            || before.digest() != plan.before_sha256
        {
            return Err(StoreError::RevisionConflict);
        }
        let mut after = before.clone();
        after.schema = MetadataSchema::V2;
        after.validate(&self.owner.state)?;
        let root = self.owner.profile.root();
        let result = (|| -> Result<[u8; 32], StoreError> {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if read_state(&tx, &self.owner.state)? != before {
                return Err(StoreError::RevisionConflict);
            }
            let backup_sha256 = verified_backup(root, &before, &self.owner.state)?;
            tx.execute("DROP TABLE provider_profiles", [])?;
            tx.execute(MetadataSchema::V2.rows_sql(), [])?;
            for row in &after.rows {
                if insert_row(&tx, MetadataSchema::V2, row)? != 1 {
                    return Err(StoreError::CorruptState);
                }
            }
            let changed=tx.execute("UPDATE provider_meta SET digest=?1 WHERE singleton=1 AND revision=?2 AND digest=?3",
                params![&after.digest()[..], before.revision as i64, &before.digest()[..]])?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            tx.pragma_update(None, "user_version", SCHEMA_V2)?;
            if read_state(&tx, &self.owner.state)? != after {
                return Err(StoreError::CorruptState);
            }
            tx.commit().map_err(|_| StoreError::OutcomeUnknown)?;
            Ok(backup_sha256)
        })();
        if !self.conn.is_autocommit() || matches!(result, Err(StoreError::OutcomeUnknown)) {
            self.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        let backup_sha256 = result?;
        match self.current() {
            Ok(actual) if actual == after => Ok(ProtocolMigrationReceipt {
                revision: after.revision,
                profile_count: after.rows.len(),
                before_sha256: before.digest(),
                after_sha256: after.digest(),
                backup_sha256,
            }),
            _ => {
                self.poisoned = true;
                Err(StoreError::OutcomeUnknown)
            }
        }
    }

    /// Native-only metadata readback; no credential or runtime capabilities.
    /// Disabled/removed entries cannot be activated through this accessor.
    pub fn enabled_metadata(
        &mut self,
        version: ProviderVersion,
    ) -> Result<ApprovedProviderMetadata, StoreError> {
        Self::enabled_metadata_from(self.current()?, version)
    }
    /// Existing metadata only, never allocate a namespace while a durable
    /// admission is unresolved. The worker rechecks its exact activation
    /// immediately before the first provider poll; all mutations still use
    /// open(), which retains the unresolved-history refusal.
    pub(super) fn read_existing_enabled(
        owner: &CatalogStore,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ApprovedProviderMetadata, StoreError> {
        let state = Self::read_existing_state(owner)?.ok_or(StoreError::Unavailable)?;
        if state.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        Self::enabled_metadata_from(state, version)
    }

    fn read_existing_state(owner: &CatalogStore) -> Result<Option<State>, StoreError> {
        owner.available()?;
        owner.write_mode()?;
        let root = owner.profile.root();
        if !check_paths(root)? {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(
            root.join(NAME),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_millis(500))?;
        conn.pragma_update(None, "trusted_schema", "OFF")?;
        checked_schema(&conn)?;
        let journal: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        if !journal.eq_ignore_ascii_case("delete") {
            return Err(StoreError::UnsupportedSchema);
        }
        check_health(&conn)?;
        // read_state verifies every historical binding, row and digest.
        let state = read_state(&conn, &owner.state)?;
        if !check_paths(root)? {
            return Err(StoreError::UnsafeStore);
        }
        Ok(Some(state))
    }

    // Explicit protocol candidate only: legacy tag6 cannot bind any
    // Anthropic metadata row, even Disabled. Historical unknown IDs retain
    // ordinary legacy behavior; never allocate metadata here.
    #[cfg(feature = "provider-protocol-activation")]
    pub(super) fn reject_nonlegacy_model_selection(
        owner: &CatalogStore,
        selection: &ModelSelection,
    ) -> Result<(), StoreError> {
        if let Some(state) = Self::read_existing_state(owner)?
            && state.rows.iter().any(|row| {
                row.summary.version.id == selection.profile_id
                    && row.summary.protocol != ProviderProtocol::OpenAiChatCompletions
            })
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(())
    }

    #[cfg(feature = "provider-protocol-activation")]
    pub(super) fn read_existing_enabled_anthropic(
        owner: &CatalogStore,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ProtocolProviderMetadata, StoreError> {
        let state = Self::read_existing_state(owner)?.ok_or(StoreError::Unavailable)?;
        Self::enabled_anthropic_from(state, expected, version)
    }

    #[cfg(feature = "provider-protocol-activation")]
    fn enabled_anthropic_from(
        state: State,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ProtocolProviderMetadata, StoreError> {
        if state.schema != MetadataSchema::V2 {
            return Err(StoreError::MigrationRequired);
        }
        if state.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        let row = state
            .rows
            .into_iter()
            .find(|row| row.summary.version.id == version.id)
            .ok_or(StoreError::InvalidInput)?;
        if row.summary.version != version {
            return Err(StoreError::RevisionConflict);
        }
        if row.summary.protocol != ProviderProtocol::AnthropicMessages
            || row.summary.credential_policy != ProviderCredentialPolicy::FreshAnthropicApiKey
            || row.summary.state != ProfileState::Enabled
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        Ok(ProtocolProviderMetadata {
            catalog_revision: expected,
            summary: row.summary,
            destination: row.destination.ok_or(StoreError::CorruptState)?,
        })
    }

    fn enabled_metadata_from(
        state: State,
        version: ProviderVersion,
    ) -> Result<ApprovedProviderMetadata, StoreError> {
        let row = state
            .rows
            .into_iter()
            .find(|r| r.summary.version.id == version.id)
            .ok_or(StoreError::InvalidInput)?;
        if row.summary.version != version {
            return Err(StoreError::RevisionConflict);
        }
        if row.summary.state != ProfileState::Enabled {
            return Err(StoreError::InvalidInput);
        }
        Ok(ApprovedProviderMetadata {
            destination: row.destination.ok_or(StoreError::CorruptState)?,
            model: row.summary.model,
            mode: legacy_mode(row.summary.protocol, row.summary.credential_policy)
                .ok_or(StoreError::CapabilitiesDisabled)?,
        })
    }
    pub fn create(
        &mut self,
        expected: u64,
        metadata: ApprovedProviderMetadata,
    ) -> Result<ProviderCommit, StoreError> {
        self.create_typed(
            expected,
            ProviderProtocol::OpenAiChatCompletions,
            legacy_policy(metadata.mode),
            metadata.destination,
            metadata.model,
        )
    }

    /// Native-only metadata candidate; never enables a worker or sends.
    pub fn create_anthropic_metadata(
        &mut self,
        expected: u64,
        metadata: ApprovedAnthropicMetadata,
    ) -> Result<ProviderCommit, StoreError> {
        self.create_typed(
            expected,
            ProviderProtocol::AnthropicMessages,
            ProviderCredentialPolicy::FreshAnthropicApiKey,
            metadata.destination,
            metadata.model,
        )
    }

    fn create_typed(
        &mut self,
        expected: u64,
        protocol: ProviderProtocol,
        credential_policy: ProviderCredentialPolicy,
        destination: String,
        model: String,
    ) -> Result<ProviderCommit, StoreError> {
        #[cfg(all(target_os = "linux", feature = "project-initial-e2e-rehearsal"))]
        if let Some(custody) = self.owner.initial_fixture.as_ref() {
            custody.check(self.owner.profile.root())?;
            if expected!=0 || protocol!=ProviderProtocol::OpenAiChatCompletions || credential_policy!=legacy_policy(ProfileMode::Anonymous)
                || destination!=custody.destination()
                || model!=pixh_provider::registry::project_evidence::owned_loopback_fixture::FIXTURE_MODEL {
                return Err(StoreError::CapabilitiesDisabled);
            }
        }
        let mut state = self.current()?;
        if state.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        if protocol != ProviderProtocol::OpenAiChatCompletions && state.schema != MetadataSchema::V2
        {
            return Err(StoreError::MigrationRequired);
        }
        if state.rows.len() >= MAX_ROWS
            || state
                .rows
                .iter()
                .filter(|r| r.summary.state != ProfileState::Removed)
                .count()
                >= MAX_ACTIVE
            || state.high_water >= MAX_REV
            || expected >= MAX_REV
        {
            return Err(StoreError::Bound);
        }
        let before_digest = state.digest();
        let version = ProviderVersion {
            id: state.high_water + 1,
            revision: 1,
        };
        state.high_water = version.id;
        state.revision += 1;
        let row = Row {
            summary: ProtocolProviderSummary {
                version,
                state: ProfileState::Disabled,
                protocol,
                credential_policy,
                model,
            },
            destination: Some(destination),
        };
        state.rows.push(row);
        let receipt = ProviderCommit {
            catalog_revision: state.revision,
            version,
            state: ProfileState::Disabled,
        };
        self.commit(state, version.id, true, receipt, before_digest)
    }
    /// Trusted native owner attests explicit user consent for state change.
    /// Enabling metadata alone cannot start a worker or model request.
    pub fn set_state(
        &mut self,
        expected: u64,
        version: ProviderVersion,
        next: ProfileState,
    ) -> Result<ProviderCommit, StoreError> {
        self.set_state_for_protocol(
            expected,
            version,
            next,
            ProviderProtocol::OpenAiChatCompletions,
        )
    }

    #[cfg(feature = "provider-protocol-activation")]
    pub(super) fn set_anthropic_state(
        &mut self,
        expected: u64,
        version: ProviderVersion,
        next: ProfileState,
    ) -> Result<ProviderCommit, StoreError> {
        if self.owner.write_mode()?.initial_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.set_state_for_protocol(expected, version, next, ProviderProtocol::AnthropicMessages)
    }

    fn set_state_for_protocol(
        &mut self,
        expected: u64,
        version: ProviderVersion,
        next: ProfileState,
        protocol: ProviderProtocol,
    ) -> Result<ProviderCommit, StoreError> {
        if self.owner.write_mode()?.initial_fixture()
            && (expected != 1
                || version != (ProviderVersion { id: 1, revision: 1 })
                || next != ProfileState::Enabled)
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let mut state = self.current()?;
        if state.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        let before_digest = state.digest();
        let row = state
            .rows
            .iter_mut()
            .find(|r| r.summary.version.id == version.id)
            .ok_or(StoreError::InvalidInput)?;
        if row.summary.version != version {
            return Err(StoreError::RevisionConflict);
        }
        if row.summary.protocol != protocol {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if row.summary.state == ProfileState::Removed || row.summary.state == next {
            return Err(StoreError::InvalidInput);
        }
        if expected >= MAX_REV || version.revision >= MAX_REV {
            return Err(StoreError::Bound);
        }
        row.summary.version.revision += 1;
        row.summary.state = next;
        if next == ProfileState::Removed {
            row.destination = None;
        }
        let receipt = ProviderCommit {
            catalog_revision: expected + 1,
            version: row.summary.version,
            state: next,
        };
        state.revision += 1;
        self.commit(state, version.id, false, receipt, before_digest)
    }
    /// Record a new explicitly authorized in-memory activation generation.
    /// No secret is stored; callers still own/manage volatile credentials.
    /// Disabled or removed metadata cannot create an activation generation.
    pub fn record_activation(
        &mut self,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ProviderCommit, StoreError> {
        self.record_activation_for_protocol(
            expected,
            version,
            ProviderProtocol::OpenAiChatCompletions,
            None,
        )
    }

    #[cfg(all(target_os = "linux", feature = "project-storage-project-initial"))]
    pub(super) fn record_project_reactivation(
        &mut self,
        expected: u64,
        version: ProviderVersion,
        metadata: &ApprovedProviderMetadata,
    ) -> Result<ProviderCommit, StoreError> {
        self.record_activation_for_protocol(
            expected,
            version,
            ProviderProtocol::OpenAiChatCompletions,
            Some(metadata),
        )
    }

    #[cfg(feature = "provider-protocol-activation")]
    pub(super) fn record_anthropic_activation(
        &mut self,
        expected: u64,
        version: ProviderVersion,
    ) -> Result<ProviderCommit, StoreError> {
        if self.owner.write_mode()?.initial_fixture() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        self.record_activation_for_protocol(
            expected,
            version,
            ProviderProtocol::AnthropicMessages,
            None,
        )
    }

    fn record_activation_for_protocol(
        &mut self,
        expected: u64,
        version: ProviderVersion,
        protocol: ProviderProtocol,
        exact_metadata: Option<&ApprovedProviderMetadata>,
    ) -> Result<ProviderCommit, StoreError> {
        if self.owner.write_mode()?.initial_fixture()
            && (expected != 2 || version != (ProviderVersion { id: 1, revision: 2 }))
        {
            return Err(StoreError::CapabilitiesDisabled);
        }
        let mut state = self.current()?;
        if state.revision != expected {
            return Err(StoreError::RevisionConflict);
        }
        let before_digest = state.digest();
        let row = state
            .rows
            .iter_mut()
            .find(|r| r.summary.version.id == version.id)
            .ok_or(StoreError::InvalidInput)?;
        if row.summary.version != version {
            return Err(StoreError::RevisionConflict);
        }
        if row.summary.protocol != protocol {
            return Err(StoreError::CapabilitiesDisabled);
        }
        if let Some(metadata) = exact_metadata
            && (row.destination.as_deref() != Some(metadata.destination())
                || row.summary.model != metadata.model()
                || legacy_mode(row.summary.protocol, row.summary.credential_policy)
                    != Some(metadata.mode()))
        {
            return Err(StoreError::RequestConflict);
        }
        if row.summary.state != ProfileState::Enabled {
            return Err(StoreError::InvalidInput);
        }
        if expected >= MAX_REV || version.revision >= MAX_REV {
            return Err(StoreError::Bound);
        }
        row.summary.version.revision += 1;
        state.revision += 1;
        let receipt = ProviderCommit {
            catalog_revision: state.revision,
            version: row.summary.version,
            state: ProfileState::Enabled,
        };
        self.commit(state, version.id, false, receipt, before_digest)
    }
    fn commit(
        &mut self,
        state: State,
        id: u64,
        insert: bool,
        receipt: ProviderCommit,
        before_digest: [u8; 32],
    ) -> Result<ProviderCommit, StoreError> {
        #[cfg(feature = "team-profile-set-activation")]
        if self.owner.team_profile_set_lock {
            return Err(StoreError::CapabilitiesDisabled);
        }
        #[cfg(feature = "provider-protocol-journal")]
        if self.owner.protocol_worker_claim.is_some() {
            return Err(StoreError::CapabilitiesDisabled);
        }
        state.validate(&self.owner.state)?;
        let row = state
            .rows
            .iter()
            .find(|r| r.summary.version.id == id)
            .ok_or(StoreError::CorruptState)?;
        let s = &row.summary;
        let mut run = || -> Result<(), StoreError> {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let before = read_state(&tx, &self.owner.state)?;
            if before.schema != state.schema
                || before.revision + 1 != state.revision
                || before.digest() != before_digest
            {
                return Err(StoreError::RevisionConflict);
            }
            let changed = if insert {
                insert_row(&tx, state.schema, row)?
            } else {
                tx.execute("UPDATE provider_profiles SET revision=?1,state=?2,destination=?3 WHERE id=?4 AND revision=?5",params![s.version.revision as i64,s.state.code(),row.destination,s.version.id as i64,(s.version.revision-1) as i64])?
            };
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            let changed=tx.execute("UPDATE provider_meta SET revision=?1,high_water=?2,digest=?3 WHERE singleton=1 AND revision=?4 AND legacy_floor=?5",params![state.revision as i64,state.high_water as i64,&state.digest()[..],before.revision as i64,state.legacy_floor as i64])?;
            if changed != 1 {
                return Err(StoreError::RevisionConflict);
            }
            read_state(&tx, &self.owner.state)?;
            tx.commit().map_err(|_| StoreError::OutcomeUnknown)?;
            Ok(())
        };
        let result = run();
        if !self.conn.is_autocommit() || matches!(result, Err(StoreError::OutcomeUnknown)) {
            self.poisoned = true;
            return Err(StoreError::OutcomeUnknown);
        }
        result?;
        // Definite commit receipt only after exact durable state readback.
        match self.current() {
            Ok(actual) if actual.digest() == state.digest() => Ok(receipt),
            _ => {
                self.poisoned = true;
                Err(StoreError::OutcomeUnknown)
            }
        }
    }
}

fn insert_row(
    tx: &Transaction<'_>,
    schema: MetadataSchema,
    row: &Row,
) -> Result<usize, StoreError> {
    let s = &row.summary;
    Ok(match schema {
        MetadataSchema::V1 => tx.execute(
            "INSERT INTO provider_profiles VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                s.version.id as i64,
                s.version.revision as i64,
                s.state.code(),
                credential_code(s.credential_policy),
                row.destination,
                s.model
            ],
        )?,
        MetadataSchema::V2 => tx.execute(
            "INSERT INTO provider_profiles VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                s.version.id as i64,
                s.version.revision as i64,
                s.state.code(),
                credential_code(s.credential_policy),
                row.destination,
                s.model,
                protocol_code(s.protocol)
            ],
        )?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        process::{Command as Child, Stdio},
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "pixh-provider-meta-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            builder.create(&path).unwrap();
            Self(path)
        }
        fn app(&self) -> PathBuf {
            self.0.join("app")
        }
        fn profile(&self) -> HostProfile {
            HostProfile::open(&self.app()).unwrap()
        }
        fn service(&self) -> (HostService, HostAuthority) {
            HostService::open(self.profile(), HostCapabilities::default()).unwrap()
        }
        fn db(&self) -> PathBuf {
            self.app().join("profile-v1").join(NAME)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn anthropic_metadata() -> ApprovedAnthropicMetadata {
        ApprovedAnthropicMetadata::confirmed_by_host(
            "https://example.test/gateway/v1/messages",
            "fixture/model",
        )
        .unwrap()
    }

    #[test]
    fn explicit_protocol_migration_preserves_identical_legacy_rows_and_backup() {
        let scratch = Scratch::new();
        let expected_version;
        {
            let (mut service, authority) = scratch.service();
            let mut db = service.open_provider_profiles(&authority).unwrap();
            assert_eq!(db.protocol_snapshot().unwrap().schema_version, 1);
            // The legacy schema already denotes OpenAI irrespective of path:
            // never infer a new protocol from an existing destination suffix.
            let first = db
                .create(
                    0,
                    ApprovedProviderMetadata::confirmed_by_host(
                        "https://example.org/gateway/v1/messages",
                        "legacy-model",
                        ProfileMode::BearerRequired,
                    )
                    .unwrap(),
                )
                .unwrap();
            let first = db
                .set_state(1, first.version, ProfileState::Enabled)
                .unwrap();
            let second = db.create(2, draft()).unwrap();
            let removed = db
                .set_state(3, second.version, ProfileState::Removed)
                .unwrap();
            let legacy = db.snapshot().unwrap();
            let before_bytes = private_database_bytes(&scratch.db()).unwrap();
            let before = db.protocol_snapshot().unwrap();
            assert_eq!(before.profiles.len(), 2);
            assert_eq!(
                before.profiles[0].protocol,
                ProviderProtocol::OpenAiChatCompletions
            );
            assert!(matches!(
                db.create_anthropic_metadata(4, anthropic_metadata()),
                Err(StoreError::MigrationRequired)
            ));
            assert_eq!(private_database_bytes(&scratch.db()).unwrap(), before_bytes);
            let plan = db.protocol_migration_plan().unwrap();
            let before_digest = plan.before_sha256();
            assert_eq!(plan.revision(), 4);
            assert_eq!(plan.profile_count(), 2);
            let receipt = db
                .migrate_protocol_metadata_after_host_approval(plan)
                .unwrap();
            assert_eq!(receipt.revision, 4);
            assert_eq!(receipt.before_sha256, before_digest);
            assert_ne!(receipt.after_sha256, before_digest);
            assert_eq!(
                receipt.backup_sha256,
                <[u8; 32]>::from(Sha256::digest(&before_bytes))
            );
            let backup = scratch
                .db()
                .with_file_name("provider-profiles-v1.pre-protocol-v2.sqlite3");
            assert_eq!(private_database_bytes(&backup).unwrap(), before_bytes);
            assert_eq!(db.snapshot().unwrap(), legacy);
            let after = db.protocol_snapshot().unwrap();
            assert_eq!(after.schema_version, 2);
            assert_eq!(after.profiles, before.profiles);
            assert_eq!(
                db.enabled_metadata(first.version).unwrap().destination(),
                "https://example.org/gateway/v1/messages"
            );
            assert!(matches!(
                db.protocol_metadata(4, removed.version),
                Err(StoreError::InvalidInput)
            ));
            let new = db
                .create_anthropic_metadata(4, anthropic_metadata())
                .unwrap();
            assert_eq!(new.version.id, 3);
            assert_eq!(new.state, ProfileState::Disabled);
            let typed = db.protocol_metadata(5, new.version).unwrap();
            assert_eq!(
                typed.summary().protocol,
                ProviderProtocol::AnthropicMessages
            );
            assert_eq!(
                typed.summary().credential_policy,
                ProviderCredentialPolicy::FreshAnthropicApiKey
            );
            assert_eq!(
                typed.destination(),
                "https://example.test/gateway/v1/messages"
            );
            assert_eq!(db.snapshot().unwrap().profiles, legacy.profiles);
            assert!(matches!(
                db.set_state(5, new.version, ProfileState::Enabled),
                Err(StoreError::CapabilitiesDisabled)
            ));
            assert!(matches!(
                db.record_activation(5, new.version),
                Err(StoreError::CapabilitiesDisabled)
            ));
            assert!(db.enabled_metadata(new.version).is_err());
            expected_version = db.record_activation(5, first.version).unwrap().version;
            assert_eq!(db.create(6, draft()).unwrap().version.id, 4);
        }
        let (mut service, authority) = scratch.service();
        let mut db = service.open_provider_profiles(&authority).unwrap();
        assert_eq!(db.protocol_snapshot().unwrap().schema_version, 2);
        assert_eq!(db.protocol_snapshot().unwrap().revision, 7);
        assert_eq!(
            db.enabled_metadata(expected_version).unwrap().model(),
            "legacy-model"
        );
        assert_eq!(db.snapshot().unwrap().profiles.len(), 3);
    }

    #[test]
    fn migration_refuses_stale_plan_wrong_adapter_or_mismatched_backup_before_ddl() {
        let scratch = Scratch::new();
        let (mut service, authority) = scratch.service();
        let stale_adapter_plan;
        {
            let mut db = service.open_provider_profiles(&authority).unwrap();
            let plan = db.protocol_migration_plan().unwrap();
            db.create(0, draft()).unwrap();
            assert!(matches!(
                db.migrate_protocol_metadata_after_host_approval(plan),
                Err(StoreError::RevisionConflict)
            ));
            stale_adapter_plan = db.protocol_migration_plan().unwrap();
        }
        let mut db = service.open_provider_profiles(&authority).unwrap();
        assert!(matches!(
            db.migrate_protocol_metadata_after_host_approval(stale_adapter_plan),
            Err(StoreError::Unauthorized)
        ));
        let before = private_database_bytes(&scratch.db()).unwrap();
        let backup = scratch
            .db()
            .with_file_name("provider-profiles-v1.pre-protocol-v2.sqlite3");
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        opts.open(&backup)
            .unwrap()
            .write_all(b"unrelated backup")
            .unwrap();
        let plan = db.protocol_migration_plan().unwrap();
        assert!(matches!(
            db.migrate_protocol_metadata_after_host_approval(plan),
            Err(StoreError::UnsafeStore)
        ));
        assert_eq!(private_database_bytes(&scratch.db()).unwrap(), before);
        assert_eq!(db.protocol_snapshot().unwrap().schema_version, 1);
        assert_eq!(fs::read(backup).unwrap(), b"unrelated backup");
    }

    #[test]
    fn v2_protocol_discriminator_is_digest_bound_and_cross_auth_is_refused() {
        let scratch = Scratch::new();
        let (mut service, authority) = scratch.service();
        let mut db = service.open_provider_profiles(&authority).unwrap();
        let plan = db.protocol_migration_plan().unwrap();
        db.migrate_protocol_metadata_after_host_approval(plan)
            .unwrap();
        let new = db
            .create_anthropic_metadata(0, anthropic_metadata())
            .unwrap();
        assert!(
            db.conn
                .execute(
                    "UPDATE provider_profiles SET mode=2 WHERE id=?1",
                    [new.version.id as i64]
                )
                .is_err()
        );
        assert_eq!(
            db.protocol_snapshot().unwrap().profiles[0].protocol,
            ProviderProtocol::AnthropicMessages
        );
        // Even a pair both valid in isolation cannot be silently rebound.
        db.conn
            .execute(
                "UPDATE provider_profiles SET protocol=1,mode=2 WHERE id=?1",
                [new.version.id as i64],
            )
            .unwrap();
        assert!(matches!(
            db.protocol_snapshot(),
            Err(StoreError::CorruptState)
        ));
    }

    fn draft() -> ApprovedProviderMetadata {
        ApprovedProviderMetadata::confirmed_by_host(
            "https://example.org/v1/chat/completions",
            "fixture/model",
            ProfileMode::BearerRequired,
        )
        .unwrap()
    }
    fn catalog_paths(scratch: &Scratch) -> (PathBuf, PathBuf) {
        let root = scratch.app().join("profile-v1");
        (root.join(DB), root.join(PRE_RUNTIME_BACKUP))
    }
    fn write_private_fixture(path: &Path, bytes: &[u8]) {
        use std::io::Write;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(path).unwrap();
        output.write_all(bytes).unwrap();
        output.sync_all().unwrap();
    }

    #[test]
    fn runtime_setup_same_lease_backup_metadata_cas_and_restart() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let (source, backup) = catalog_paths(&scratch);
        assert_eq!(
            actor.model_runtime_setup_state().unwrap(),
            ModelRuntimeSetupState {
                revision: 0,
                body_storage: false,
                runtime_enabled: false
            }
        );
        assert!(matches!(
            actor.provider_snapshot(),
            Err(StoreError::CapabilitiesDisabled)
        ));
        assert!(!scratch.db().exists());
        assert!(!backup.exists());
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 1)
            .unwrap();
        actor
            .append_user_message_local(1, scope, "synthetic local text")
            .unwrap();
        let before = fs::read(&source).unwrap();
        assert!(matches!(
            actor.enable_model_runtime(1),
            Err(StoreError::RevisionConflict)
        ));
        assert!(!backup.exists());
        assert_eq!(
            actor.enable_model_runtime(2).unwrap(),
            ModelRuntimeSetupState {
                revision: 2,
                body_storage: true,
                runtime_enabled: true
            }
        );
        assert_eq!(fs::read(&backup).unwrap(), before);
        assert_ne!(fs::read(&source).unwrap(), before);
        assert!(matches!(
            HostProfile::open(&scratch.app()),
            Err(pixh_host::HostError::Occupied)
        ));
        let long = "x".repeat(MAX_USER_BODY_BYTES);
        let receipt = actor
            .append_user_message_body_local(2, scope, &long)
            .unwrap();
        assert_eq!(receipt.revision, 3);
        assert!(!scratch.db().exists());
        assert_eq!(actor.provider_snapshot().unwrap().revision, 0);
        let created = actor.create_provider_profile(0, draft()).unwrap();
        assert_eq!(created.state, ProfileState::Disabled);
        assert!(matches!(
            actor.enabled_provider_metadata(1, created.version),
            Err(StoreError::InvalidInput)
        ));
        assert!(matches!(
            actor.create_provider_profile(0, draft()),
            Err(StoreError::RevisionConflict)
        ));
        let enabled = actor
            .set_provider_profile_state(1, created.version, ProfileState::Enabled)
            .unwrap();
        let activated = actor.activate_provider_profile(2, enabled.version).unwrap();
        assert!(matches!(
            actor.enabled_provider_metadata(2, activated.version),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.enabled_provider_metadata(3, enabled.version),
            Err(StoreError::RevisionConflict)
        ));
        let metadata = actor
            .enabled_provider_metadata(3, activated.version)
            .unwrap();
        assert_eq!(
            metadata.destination(),
            "https://example.org/v1/chat/completions"
        );
        assert_eq!(metadata.model(), "fixture/model");
        assert_eq!(metadata.mode(), ProfileMode::BearerRequired);
        actor.shutdown().unwrap();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert_eq!(
            actor.model_runtime_setup_state().unwrap(),
            ModelRuntimeSetupState {
                revision: 3,
                body_storage: true,
                runtime_enabled: false
            }
        );
        assert!(matches!(
            actor.provider_snapshot(),
            Err(StoreError::CapabilitiesDisabled)
        ));
        let page = actor
            .read_transcript(TranscriptRead {
                scope,
                expected_revision: 3,
                after_revision: 0,
                limit: 10,
            })
            .unwrap();
        assert_eq!(page.entries[0].text, "synthetic local text");
        assert_eq!(page.entries[1].text, long);
        assert!(actor.enable_model_runtime(3).unwrap().runtime_enabled);
        assert_eq!(actor.provider_snapshot().unwrap().revision, 3);
        assert_eq!(
            actor
                .enabled_provider_metadata(3, activated.version)
                .unwrap()
                .model(),
            "fixture/model"
        );
        assert_eq!(fs::read(&backup).unwrap(), before);
        actor.shutdown().unwrap();
    }

    #[test]
    fn runtime_setup_refuses_pending_run_and_reuses_only_exact_backup() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let (source, backup) = catalog_paths(&scratch);
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 1)
            .unwrap();
        let queued = actor.queue_local(scope.workspace, scope.epoch, 1).unwrap();
        assert!(matches!(
            actor.enable_model_runtime(queued.revision),
            Err(StoreError::Unavailable)
        ));
        assert!(!backup.exists());
        let key = RunKey {
            workspace: scope.workspace,
            epoch: scope.epoch,
            run: RunId::new(queued.runs[0].id.parse().unwrap()).unwrap(),
        };
        let closed = actor.cancel_queued_local(key, queued.revision).unwrap();
        let before = fs::read(&source).unwrap();
        #[cfg(unix)]
        write_private_fixture(&backup, &before);
        // On Windows a new backup is required: stable handle link-count
        // proof for an existing backup is not yet available.
        assert_eq!(
            actor
                .enable_model_runtime(closed.revision)
                .unwrap()
                .revision,
            closed.revision
        );
        assert_eq!(fs::read(&backup).unwrap(), before);
        actor.shutdown().unwrap();
    }

    #[test]
    fn exact_existing_activation_read_during_unresolved_admission_is_read_only() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor.enable_model_runtime(0).unwrap();
        assert!(matches!(
            actor.enabled_provider_metadata(0, ProviderVersion { id: 1, revision: 1 }),
            Err(StoreError::Unavailable)
        ));
        assert!(!scratch.db().exists());
        let created = actor.create_provider_profile(0, draft()).unwrap();
        let enabled = actor
            .set_provider_profile_state(1, created.version, ProfileState::Enabled)
            .unwrap();
        let activated = actor.activate_provider_profile(2, enabled.version).unwrap();
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 1)
            .unwrap();
        let user = actor
            .append_user_message_body_local(1, scope, "synthetic text")
            .unwrap()
            .request_id;
        let selection = ModelSelection {
            profile_id: activated.version.id,
            profile_revision: activated.version.revision,
            model: "fixture/model".into(),
            context_sha256: actor.read_model_context(scope, user, 2).unwrap().sha256,
        };
        let admission = actor
            .admit_model_run(2, scope, user, selection.clone())
            .unwrap();
        let Some(Intent::Launch { key, fence }) = admission.intent else {
            panic!("fixture admission missing")
        };
        let before = fs::read(scratch.db()).unwrap();
        assert_eq!(
            actor
                .enabled_provider_metadata(3, activated.version)
                .unwrap()
                .model(),
            "fixture/model"
        );
        assert!(matches!(
            actor.enabled_provider_metadata(2, activated.version),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.enabled_provider_metadata(3, enabled.version),
            Err(StoreError::RevisionConflict)
        ));
        assert!(matches!(
            actor.create_provider_profile(3, draft()),
            Err(StoreError::Unavailable)
        ));
        assert!(matches!(
            actor.set_provider_profile_state(3, activated.version, ProfileState::Disabled),
            Err(StoreError::Unavailable)
        ));
        assert!(matches!(
            actor.activate_provider_profile(3, activated.version),
            Err(StoreError::Unavailable)
        ));
        assert_eq!(fs::read(scratch.db()).unwrap(), before);
        assert_eq!(
            actor.model_runtime_setup_state().unwrap().revision,
            admission.revision
        );
        let cancelled = actor
            .cancel_model_admission(admission.revision, key)
            .unwrap();
        actor
            .record_model_end(
                cancelled.revision,
                key,
                fence,
                user,
                &selection,
                ModelEndReason::NotAttempted,
            )
            .unwrap();
        actor.shutdown().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn exact_existing_backup_on_windows_refused_without_link_count_proof() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let (source, backup) = catalog_paths(&scratch);
        let before = fs::read(&source).unwrap();
        write_private_fixture(&backup, &before);
        assert!(matches!(
            actor.enable_model_runtime(0),
            Err(StoreError::UnsafeStore)
        ));
        assert_eq!(fs::read(&source).unwrap(), before);
        assert_eq!(fs::read(&backup).unwrap(), before);
        actor.shutdown().unwrap();
    }

    #[test]
    fn runtime_setup_unsafe_backup_preserved_and_no_migration() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let (source, backup) = catalog_paths(&scratch);
        let before = fs::read(&source).unwrap();
        write_private_fixture(&backup, b"not the original catalog");
        assert!(matches!(
            actor.enable_model_runtime(0),
            Err(StoreError::UnsafeStore)
        ));
        assert_eq!(fs::read(&source).unwrap(), before);
        assert_eq!(fs::read(&backup).unwrap(), b"not the original catalog");
        actor.shutdown().unwrap();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        assert!(!actor.model_runtime_setup_state().unwrap().body_storage);
        actor.shutdown().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn runtime_setup_backup_link_refused_without_touching_target() {
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        let (source, backup) = catalog_paths(&scratch);
        let before = fs::read(source).unwrap();
        let sentinel = scratch.0.join("sentinel");
        write_private_fixture(&sentinel, b"untouched");
        std::os::unix::fs::symlink(&sentinel, &backup).unwrap();
        assert!(matches!(
            actor.enable_model_runtime(0),
            Err(StoreError::UnsafeStore)
        ));
        assert_eq!(fs::read(&sentinel).unwrap(), b"untouched");
        assert_eq!(fs::read(backup.parent().unwrap().join(DB)).unwrap(), before);
        assert!(
            fs::symlink_metadata(&backup)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        actor.shutdown().unwrap();
    }

    #[test]
    fn explicit_opt_in_exclusive_lease_cas_tombstone_and_exact_reopen() {
        let scratch = Scratch::new();
        let (mut service, authority) = scratch.service();
        assert!(!scratch.db().exists());
        let other = Scratch::new();
        let (_elsewhere, wrong) = other.service();
        assert!(matches!(
            service.open_provider_profiles(&wrong),
            Err(StoreError::Unauthorized)
        ));
        assert!(!scratch.db().exists());
        let before = fs::read(scratch.app().join("profile-v1").join(DB)).unwrap();
        {
            let mut db = service.open_provider_profiles(&authority).unwrap();
            assert!(matches!(
                HostProfile::open(&scratch.app()),
                Err(pixh_host::HostError::Occupied)
            ));
            assert_eq!(db.snapshot().unwrap().revision, 0);
            let first = db.create(0, draft()).unwrap();
            assert_eq!(first.version, ProviderVersion { id: 1, revision: 1 });
            assert_eq!(first.state, ProfileState::Disabled);
            assert!(matches!(
                db.create(0, draft()),
                Err(StoreError::RevisionConflict)
            ));
            assert!(matches!(
                db.enabled_metadata(first.version),
                Err(StoreError::InvalidInput)
            ));
            let enabled = db
                .set_state(1, first.version, ProfileState::Enabled)
                .unwrap();
            assert!(matches!(
                db.enabled_metadata(first.version),
                Err(StoreError::RevisionConflict)
            ));
            assert_eq!(
                db.enabled_metadata(enabled.version).unwrap().destination(),
                "https://example.org/v1/chat/completions"
            );
            let snapshot = db.snapshot().unwrap();
            assert!(!format!("{snapshot:?}").contains("example.org"));
            assert!(matches!(
                db.set_state(1, enabled.version, ProfileState::Removed),
                Err(StoreError::RevisionConflict)
            ));
            let removed = db
                .set_state(2, enabled.version, ProfileState::Removed)
                .unwrap();
            assert_eq!(removed.version.revision, 3);
            assert!(matches!(
                db.set_state(3, removed.version, ProfileState::Enabled),
                Err(StoreError::InvalidInput)
            ));
            let second = db.create(3, draft()).unwrap();
            assert_eq!(second.version.id, 2);
        }
        assert_eq!(
            fs::read(scratch.app().join("profile-v1").join(DB)).unwrap(),
            before
        );
        drop(service);
        let (mut service, authority) = scratch.service();
        let mut db = service.open_provider_profiles(&authority).unwrap();
        let snapshot = db.snapshot().unwrap();
        assert_eq!(snapshot.revision, 4);
        assert_eq!(snapshot.profiles[0].state, ProfileState::Removed);
        assert_eq!(snapshot.profiles[1].version.id, 2);
        assert_eq!(db.create(4, draft()).unwrap().version.id, 3);
    }

    #[test]
    fn explicit_local_anonymous_metadata_survives_same_actor_reopen_without_credential() {
        let url = "http://127.0.0.1:11434/v1/chat/completions";
        for invalid in [
            "http://127.0.0.2:11434/v1",
            "http://127.1:11434/v1",
            "http://localhost:11434/v1",
            "https://example.org/v1",
            "http://127.0.0.1/v1",
        ] {
            assert!(
                ApprovedProviderMetadata::confirmed_local_anonymous_by_host(invalid, "fixture")
                    .is_err()
            );
        }
        assert!(
            !ApprovedProviderMetadata::confirmed_by_host(
                url,
                "fixture",
                ProfileMode::BearerRequired
            )
            .unwrap()
            .matches_local_anonymous()
        );
        assert!(!draft().matches_local_anonymous());
        let scratch = Scratch::new();
        let actor = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        actor.enable_model_runtime(0).unwrap();
        let created = actor
            .create_provider_profile(
                0,
                ApprovedProviderMetadata::confirmed_local_anonymous_by_host(url, "fixture")
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(created.state, ProfileState::Disabled);
        let enabled = actor
            .set_provider_profile_state(1, created.version, ProfileState::Enabled)
            .unwrap();
        let row = actor.enabled_provider_metadata(2, enabled.version).unwrap();
        assert!(row.matches_local_anonymous());
        assert_eq!(row.destination(), url);
        assert_eq!(row.mode(), ProfileMode::Anonymous);
        assert_eq!(
            actor.provider_snapshot().unwrap().profiles[0].transport,
            ProviderTransport::LocalLoopbackAnonymous
        );
        assert_eq!(
            ProviderTransport::from_metadata(Some(url), ProfileMode::BearerRequired),
            ProviderTransport::Unavailable
        );
        assert_eq!(
            ProviderTransport::from_metadata(None, ProfileMode::Anonymous),
            ProviderTransport::Unavailable
        );
        assert!(!format!("{:?}", actor.provider_snapshot().unwrap()).contains(url));
        actor.shutdown().unwrap();
        let reopened = CatalogActor::open(scratch.profile(), HostCapabilities::default()).unwrap();
        reopened.enable_model_runtime(0).unwrap();
        let row = reopened
            .enabled_provider_metadata(2, enabled.version)
            .unwrap();
        assert!(row.matches_local_anonymous());
        assert_eq!(row.destination(), url);
        reopened.shutdown().unwrap();
    }

    #[test]
    fn canonical_policy_model_intersection_and_active_capacity() {
        for url in [
            "https://EXAMPLE.org/a/../v1",
            "https://example.org:443/v1",
            "https://u:secret@example.org/v1",
            "https://example.org/v1?q=secret",
            "https://example.org/v1#fragment",
            "https://127.0.0.1/v1",
            "http://localhost/v1",
            "http://example.org/v1",
            "https://10.0.0.1/v1",
        ] {
            assert!(
                ApprovedProviderMetadata::confirmed_by_host(url, "m", ProfileMode::Anonymous)
                    .is_err()
            );
        }
        assert!(
            ApprovedProviderMetadata::confirmed_by_host(
                "http://[::1]:18080/v1",
                "a/b:1",
                ProfileMode::Anonymous
            )
            .is_ok()
        );
        for bad in ["", "a@b", "a+b", "中文", "with space"] {
            assert!(
                ApprovedProviderMetadata::confirmed_by_host(
                    "https://example.org/v1",
                    bad,
                    ProfileMode::BearerRequired
                )
                .is_err()
            );
        }
        assert!(
            ApprovedProviderMetadata::confirmed_by_host(
                "https://example.org/v1",
                &"a".repeat(129),
                ProfileMode::BearerRequired
            )
            .is_err()
        );
        let scratch = Scratch::new();
        let (mut service, authority) = scratch.service();
        let mut db = service.open_provider_profiles(&authority).unwrap();
        for i in 0..MAX_ACTIVE as u64 {
            assert_eq!(db.create(i, draft()).unwrap().version.id, i + 1);
        }
        assert!(matches!(
            db.create(MAX_ACTIVE as u64, draft()),
            Err(StoreError::Bound)
        ));
        let old = db.snapshot().unwrap().profiles[0].version;
        db.set_state(MAX_ACTIVE as u64, old, ProfileState::Removed)
            .unwrap();
        assert_eq!(
            db.create(MAX_ACTIVE as u64 + 1, draft())
                .unwrap()
                .version
                .id,
            MAX_ACTIVE as u64 + 1
        );
    }

    fn add_history(scratch: &Scratch, profile: u64, close: bool) {
        let caps = HostCapabilities {
            runtime: true,
            teams: true,
        };
        let actor = CatalogActor::open_with_body_storage(scratch.profile(), caps).unwrap();
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        actor
            .create_workspace(0, scope.workspace, scope.epoch, "Fixture", 1)
            .unwrap();
        let user = actor
            .append_user_message_local(1, scope, "synthetic local input")
            .unwrap()
            .request_id;
        let selection = ModelSelection {
            profile_id: profile,
            profile_revision: 1,
            model: "fixture/model".into(),
            context_sha256: actor.read_model_context(scope, user, 2).unwrap().sha256,
        };
        let admission = actor
            .admit_model_run(2, scope, user, selection.clone())
            .unwrap();
        let Some(Intent::Launch { key, fence }) = admission.intent else {
            panic!("fixture admission missing")
        };
        if close {
            let cancelled = actor.cancel_model_admission(3, key).unwrap();
            actor
                .record_model_end(
                    cancelled.revision,
                    key,
                    fence,
                    user,
                    &selection,
                    ModelEndReason::NotAttempted,
                )
                .unwrap();
        }
        actor.shutdown().unwrap();
    }

    #[test]
    fn historical_floor_uses_real_journal_and_rejects_collision_or_unresolved() {
        let scratch = Scratch::new();
        add_history(&scratch, 99, true);
        let (mut service, authority) = scratch.service();
        let mut db = service.open_provider_profiles(&authority).unwrap();
        assert_eq!(db.create(0, draft()).unwrap().version.id, 100);
        drop(db);
        drop(service);
        let stale = Scratch::new();
        {
            let (mut service, authority) = stale.service();
            service
                .open_provider_profiles(&authority)
                .unwrap()
                .create(0, draft())
                .unwrap();
        }
        add_history(&stale, 99, true);
        let (mut service, authority) = stale.service();
        let before = fs::read(stale.db()).unwrap();
        assert!(matches!(
            service.open_provider_profiles(&authority),
            Err(StoreError::CorruptState)
        ));
        assert_eq!(fs::read(stale.db()).unwrap(), before);

        let unresolved = Scratch::new();
        add_history(&unresolved, 99, false);
        let (mut service, authority) = unresolved.service();
        assert!(matches!(
            service.open_provider_profiles(&authority),
            Err(StoreError::Unavailable)
        ));
        assert!(!unresolved.db().exists());

        let ceiling = Scratch::new();
        add_history(&ceiling, MAX_REV - 1, true);
        let (mut service, authority) = ceiling.service();
        let mut db = service.open_provider_profiles(&authority).unwrap();
        assert_eq!(db.create(0, draft()).unwrap().version.id, MAX_REV);
        assert!(matches!(db.create(1, draft()), Err(StoreError::Bound)));
    }

    #[test]
    fn orphan_rollback_journal_and_oversized_row_inventory_fail_closed() {
        let scratch = Scratch::new();
        let (mut service, authority) = scratch.service();
        let path = scratch.db().with_file_name(format!("{NAME}-journal"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&path).unwrap().sync_all().unwrap();
        assert!(matches!(
            service.open_provider_profiles(&authority),
            Err(StoreError::UnsafeStore)
        ));
        assert!(path.exists() && !scratch.db().exists());
        fs::remove_file(path).unwrap();
        {
            let mut db = service.open_provider_profiles(&authority).unwrap();
            // Synthetic existing over-bound inventory; opening must reject
            // before allocating an unbounded row vector or issuing an ID.
            let tx = db.conn.transaction().unwrap();
            for i in 1..=MAX_ROWS + 1 {
                tx.execute(
                    "INSERT INTO provider_profiles VALUES(?1,1,3,1,NULL,'fixture/model')",
                    [i as i64],
                )
                .unwrap();
            }
            tx.commit().unwrap();
            assert!(matches!(db.snapshot(), Err(StoreError::Bound)));
        }
        let before = fs::read(scratch.db()).unwrap();
        assert!(matches!(
            service.open_provider_profiles(&authority),
            Err(StoreError::Bound)
        ));
        assert_eq!(fs::read(scratch.db()).unwrap(), before);
    }

    #[test]
    fn corrupted_or_unrecognized_files_are_never_reset() {
        let scratch = Scratch::new();
        {
            let (mut service, authority) = scratch.service();
            service
                .open_provider_profiles(&authority)
                .unwrap()
                .create(0, draft())
                .unwrap();
        }
        {
            let owner = scratch.profile();
            let conn = Connection::open(scratch.db()).unwrap();
            conn.execute(
                "UPDATE provider_profiles SET destination='https://example.net/v1' WHERE id=1",
                [],
            )
            .unwrap();
            drop(conn);
            drop(owner);
        }
        let before = fs::read(scratch.db()).unwrap();
        let (mut service, authority) = scratch.service();
        assert!(matches!(
            service.open_provider_profiles(&authority),
            Err(StoreError::CorruptState)
        ));
        assert_eq!(fs::read(scratch.db()).unwrap(), before);

        let scratch = Scratch::new();
        let (mut service, authority) = scratch.service();
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(scratch.db()).unwrap().sync_all().unwrap();
        assert!(matches!(
            service.open_provider_profiles(&authority),
            Err(StoreError::UnsupportedSchema)
        ));
        assert_eq!(fs::metadata(scratch.db()).unwrap().len(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn unsafe_link_and_sidecar_refused_without_touching_target() {
        let scratch = Scratch::new();
        let (mut service, authority) = scratch.service();
        let target = scratch.0.join("sentinel");
        fs::write(&target, b"untouched").unwrap();
        std::os::unix::fs::symlink(&target, scratch.db()).unwrap();
        assert!(matches!(
            service.open_provider_profiles(&authority),
            Err(StoreError::UnsafeStore)
        ));
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
        fs::remove_file(scratch.db()).unwrap();
        std::os::unix::fs::symlink(
            &target,
            scratch.db().with_file_name(format!("{NAME}-journal")),
        )
        .unwrap();
        assert!(matches!(
            service.open_provider_profiles(&authority),
            Err(StoreError::UnsafeStore)
        ));
        assert_eq!(fs::read(&target).unwrap(), b"untouched");
    }

    #[test]
    #[ignore = "fixed child fixture only"]
    fn crash_child() {
        let Some(root) = std::env::var_os("PIXH_PROFILE_METADATA_TEST_ROOT") else {
            return;
        };
        let stage = std::env::var("PIXH_PROFILE_METADATA_TEST_STAGE").unwrap();
        let (mut service, authority) = HostService::open(
            HostProfile::open(Path::new(&root)).unwrap(),
            HostCapabilities::default(),
        )
        .unwrap();
        let mut db = service.open_provider_profiles(&authority).unwrap();
        if stage == "before" {
            // Actual uncommitted SQLite page change, then exit without Drop.
            let tx = db
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            tx.execute(
                "UPDATE provider_meta SET high_water=77 WHERE singleton=1",
                [],
            )
            .unwrap();
            std::process::exit(75);
        }
        db.create(0, draft()).unwrap();
        std::process::exit(76);
    }
    #[test]
    fn process_exit_rollback_and_committed_reopen_preserve_exact_metadata() {
        let scratch = Scratch::new();
        {
            let (mut service, auth) = scratch.service();
            service.open_provider_profiles(&auth).unwrap();
        }
        for (stage, expected, revision) in [("before", 75, 0), ("after", 76, 1)] {
            let status = Child::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "provider_profiles::tests::crash_child",
                ])
                .env("PIXH_PROFILE_METADATA_TEST_ROOT", scratch.app())
                .env("PIXH_PROFILE_METADATA_TEST_STAGE", stage)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(expected));
            let (mut service, authority) = scratch.service();
            assert_eq!(
                service
                    .open_provider_profiles(&authority)
                    .unwrap()
                    .snapshot()
                    .unwrap()
                    .revision,
                revision
            );
        }
    }
}
