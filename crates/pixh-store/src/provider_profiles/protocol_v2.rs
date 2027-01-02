//! Explicit same-database provider protocol metadata evolution. This module
//! has no model execution, worker activation, credential field, IPC or
//! automatic migration. The sole existing CatalogStore lease is required.

use super::*;
use pixh_provider::registry::protocol::ProfileDraft;
pub use pixh_provider::registry::protocol::{
    CredentialPolicy as ProviderCredentialPolicy, Protocol as ProviderProtocol,
};
use std::sync::Arc;

pub(super) const SCHEMA_V2: i64 = 2;
pub(super) const PROFILE_ROWS_V2: &str = "CREATE TABLE provider_profiles (id INTEGER PRIMARY KEY CHECK(id>0), revision INTEGER NOT NULL CHECK(revision>0), state INTEGER NOT NULL CHECK(state IN (1,2,3)), mode INTEGER NOT NULL CHECK(mode IN (1,2,3)), destination TEXT, model TEXT NOT NULL CHECK(length(model)>0 AND length(model)<=128), protocol INTEGER NOT NULL CHECK(protocol IN (1,2)), CHECK((state=3 AND destination IS NULL) OR (state!=3 AND destination IS NOT NULL)), CHECK((protocol=1 AND mode IN (1,2)) OR (protocol=2 AND mode=3))) STRICT";
const BACKUP: &str = "provider-profiles-v1.pre-protocol-v2.sqlite3";

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum MetadataSchema {
    V1,
    V2,
}
impl MetadataSchema {
    pub(super) fn sql_version(self) -> i64 {
        match self {
            Self::V1 => SCHEMA,
            Self::V2 => SCHEMA_V2,
        }
    }
    pub(super) fn rows_sql(self) -> &'static str {
        match self {
            Self::V1 => PROFILE_ROWS,
            Self::V2 => PROFILE_ROWS_V2,
        }
    }
}

pub(super) fn protocol_code(protocol: ProviderProtocol) -> i64 {
    match protocol {
        ProviderProtocol::OpenAiChatCompletions => 1,
        ProviderProtocol::AnthropicMessages => 2,
    }
}
pub(super) fn credential_code(policy: ProviderCredentialPolicy) -> i64 {
    match policy {
        ProviderCredentialPolicy::Anonymous => ProfileMode::Anonymous.code(),
        ProviderCredentialPolicy::OpenAiBearer => ProfileMode::BearerRequired.code(),
        ProviderCredentialPolicy::FreshAnthropicApiKey => 3,
    }
}
pub(super) fn legacy_policy(mode: ProfileMode) -> ProviderCredentialPolicy {
    match mode {
        ProfileMode::Anonymous => ProviderCredentialPolicy::Anonymous,
        ProfileMode::BearerRequired => ProviderCredentialPolicy::OpenAiBearer,
    }
}
pub(super) fn legacy_mode(
    protocol: ProviderProtocol,
    policy: ProviderCredentialPolicy,
) -> Option<ProfileMode> {
    match (protocol, policy) {
        (ProviderProtocol::OpenAiChatCompletions, ProviderCredentialPolicy::Anonymous) => {
            Some(ProfileMode::Anonymous)
        }
        (ProviderProtocol::OpenAiChatCompletions, ProviderCredentialPolicy::OpenAiBearer) => {
            Some(ProfileMode::BearerRequired)
        }
        _ => None,
    }
}
pub(super) fn decode_pair(
    protocol: i64,
    mode: i64,
) -> Result<(ProviderProtocol, ProviderCredentialPolicy), StoreError> {
    match (protocol, mode) {
        (1, 1 | 2) => Ok((
            ProviderProtocol::OpenAiChatCompletions,
            legacy_policy(ProfileMode::decode(mode)?),
        )),
        (2, 3) => Ok((
            ProviderProtocol::AnthropicMessages,
            ProviderCredentialPolicy::FreshAnthropicApiKey,
        )),
        _ => Err(StoreError::CorruptState),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProtocolProviderSummary {
    pub version: ProviderVersion,
    pub state: ProfileState,
    pub protocol: ProviderProtocol,
    pub credential_policy: ProviderCredentialPolicy,
    pub model: String,
}
impl ProtocolProviderSummary {
    pub(super) fn legacy(self, destination: Option<&str>) -> Option<ProviderSummary> {
        let mode = legacy_mode(self.protocol, self.credential_policy)?;
        Some(ProviderSummary {
            version: self.version,
            state: self.state,
            mode,
            model: self.model,
            transport: ProviderTransport::from_metadata(destination, mode),
        })
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProtocolProviderSnapshot {
    pub schema_version: u8,
    pub revision: u64,
    pub profiles: Vec<ProtocolProviderSummary>,
}

/// Only explicit native approval of the new protocol and complete route.
/// The existing provider draft validator enforces the same HTTPS endpoint,
/// Messages path, model grammar, and fresh API-key policy, without network.
pub struct ApprovedAnthropicMetadata {
    pub(super) destination: String,
    pub(super) model: String,
}
impl ApprovedAnthropicMetadata {
    pub fn confirmed_by_host(destination: &str, model: &str) -> Result<Self, StoreError> {
        let draft = ProfileDraft::https(
            ProviderProtocol::AnthropicMessages,
            destination,
            model,
            ProviderCredentialPolicy::FreshAnthropicApiKey,
        )
        .map_err(|_| StoreError::InvalidInput)?;
        let review = draft.review();
        Ok(Self {
            destination: review.destination().to_owned(),
            model: review.model().as_str().to_owned(),
        })
    }
}

/// Native-only immutable exact catalog readback, not an enabled worker or
/// request authority. No key/credential status; destination may be private.
pub struct ProtocolProviderMetadata {
    pub(super) catalog_revision: u64,
    pub(super) summary: ProtocolProviderSummary,
    pub(super) destination: String,
}
impl ProtocolProviderMetadata {
    pub fn catalog_revision(&self) -> u64 {
        self.catalog_revision
    }
    pub fn summary(&self) -> &ProtocolProviderSummary {
        &self.summary
    }
    pub fn destination(&self) -> &str {
        &self.destination
    }
}

pub(super) fn validate_protocol_row(
    schema: MetadataSchema,
    summary: &ProtocolProviderSummary,
    destination: Option<&str>,
) -> Result<(), StoreError> {
    let legacy = legacy_mode(summary.protocol, summary.credential_policy).is_some();
    match (schema, legacy, summary.protocol, summary.credential_policy) {
        (_, true, ProviderProtocol::OpenAiChatCompletions, _) => {
            if let Some(dest) = destination {
                validate_destination(dest)?;
            }
        }
        (
            MetadataSchema::V2,
            false,
            ProviderProtocol::AnthropicMessages,
            ProviderCredentialPolicy::FreshAnthropicApiKey,
        ) => {
            // Explicit metadata activation build only. Older/non-opt-in
            // builds refuse an Enabled Anthropic row. Even this feature
            // does NOT grant model admission or a protocol-aware worker.
            if summary.state == ProfileState::Enabled
                && !cfg!(feature = "provider-protocol-activation")
            {
                return Err(StoreError::InvalidInput);
            }
            if let Some(dest) = destination {
                ApprovedAnthropicMetadata::confirmed_by_host(dest, &summary.model)?;
            }
        }
        _ => return Err(StoreError::InvalidInput),
    }
    Ok(())
}

/// One-use preview tied to this exact leased adapter instance and state.
/// Private native owner may approve only after reviewing the digest/revision.
pub struct ProtocolMigrationPlan {
    pub(super) authority: Arc<()>,
    pub(super) revision: u64,
    pub(super) profile_count: usize,
    pub(super) before_sha256: [u8; 32],
}
impl ProtocolMigrationPlan {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn profile_count(&self) -> usize {
        self.profile_count
    }
    pub fn before_sha256(&self) -> [u8; 32] {
        self.before_sha256
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtocolMigrationReceipt {
    pub revision: u64,
    pub profile_count: usize,
    pub before_sha256: [u8; 32],
    pub after_sha256: [u8; 32],
    pub backup_sha256: [u8; 32],
}

/// Copy exact private v1 bytes under an IMMEDIATE transaction *before* any
/// DDL or row change. Reuses the owner's existing private file/sidecar checks.
/// No mismatched/preexisting Windows backup is adopted or overwritten.
pub(super) fn verified_backup(
    root: &Path,
    before: &State,
    history: &Catalog,
) -> Result<[u8; 32], StoreError> {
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
    let source = root.join(NAME);
    let backup = root.join(BACKUP);
    no_backup_sidecars(&source)?;
    no_backup_sidecars(&backup)?;
    let bytes = private_database_bytes(&source)?;
    let found = check_file(&backup, true)?;
    #[cfg(windows)]
    if found {
        return Err(StoreError::UnsafeStore);
    }
    if !found {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(0x0020_0000);
        }
        let mut output = opts.open(&backup)?;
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
    let mut sync_opts = OpenOptions::new();
    sync_opts.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        sync_opts.custom_flags(0x0020_0000);
    }
    let sync_file = sync_opts.open(&backup)?;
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
    backup_conn.busy_timeout(Duration::from_millis(500))?;
    backup_conn.pragma_update(None, "trusted_schema", "OFF")?;
    let journal: String = backup_conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    if !journal.eq_ignore_ascii_case("delete") {
        return Err(StoreError::UnsupportedSchema);
    }
    check_health(&backup_conn)?;
    if &read_state(&backup_conn, history)? != before {
        return Err(StoreError::CorruptState);
    }
    drop(backup_conn);
    no_backup_sidecars(&backup)?;
    no_backup_sidecars(&source)?;
    if private_database_bytes(&backup)? != bytes || private_database_bytes(&source)? != bytes {
        return Err(StoreError::UnsafeStore);
    }
    Ok(Sha256::digest(&bytes).into())
}
