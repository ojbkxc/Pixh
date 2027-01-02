//! Explicit trusted native owner adapter for management-only signed bundles.
//! No renderer-selected file, network, WASM execution, automatic trust
//! restore, raw secret, or arbitrary approval token. The native desktop must
//! obtain real OS consent to each retained review and verify window/session
//! on receipt. Rust crate visibility is not a sandbox for privileged callers.
use super::*;
use plugin_package::TrustedSource;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::path::Path;

pub const MAX_TRUST_DESCRIPTOR_BYTES: usize = 32 * 1024;
const MAX_TRUST_SOURCES: usize = 8;
const MAX_APPROVED_PLUGIN_IDS: usize = 32;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TrustDescriptor {
    schema_version: u16,
    sources: Vec<TrustSourceDescriptor>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TrustSourceDescriptor {
    source_id: SourceId,
    signer_id: SignerId,
    public_key_hex: Sha256Hex,
    plugin_ids: Vec<PluginId>,
}

#[derive(Clone, Eq, PartialEq, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TrustSourceView {
    pub source_id: SourceId,
    pub signer_id: SignerId,
    pub signer_key_sha256: Sha256Hex,
    pub plugin_ids: Vec<PluginId>,
}

/// Move-only retained actual parsed public trust descriptor and exact
/// bounded display. No constructor from renderer approval or caller hashes.
pub struct NativeTrustReview {
    trust: TrustStore,
    sources: Vec<TrustSourceView>,
    descriptor_sha256: Sha256Hex,
}
impl NativeTrustReview {
    /// Source descriptor is selected by the native file picker, not IPC.
    /// Accept whitespace in JSON, but canonicalize parsed typed fields
    /// and require sorted unique source/plugin identifiers. Review binds
    /// all canonical values; no key is inherited or persisted.
    pub fn from_selected_descriptor(bytes: &[u8]) -> Result<Self, ManagerError> {
        if bytes.is_empty() || bytes.len() > MAX_TRUST_DESCRIPTOR_BYTES {
            return Err(ManagerError::InvalidRequest);
        }
        let wire: TrustDescriptor =
            serde_json::from_slice(bytes).map_err(|_| ManagerError::InvalidRequest)?;
        if wire.schema_version != 1
            || wire.sources.is_empty()
            || wire.sources.len() > MAX_TRUST_SOURCES
            || wire
                .sources
                .windows(2)
                .any(|rows| rows[0].source_id >= rows[1].source_id)
            || wire
                .sources
                .iter()
                .map(|s| s.plugin_ids.len())
                .sum::<usize>()
                > MAX_APPROVED_PLUGIN_IDS
        {
            return Err(ManagerError::InvalidRequest);
        }
        let canonical = serde_json::to_vec(&wire).map_err(|_| ManagerError::InvalidRequest)?;
        let mut trusted = Vec::new();
        let mut sources = Vec::new();
        for row in wire.sources {
            if row.plugin_ids.is_empty() || row.plugin_ids.windows(2).any(|ids| ids[0] >= ids[1]) {
                return Err(ManagerError::InvalidRequest);
            }
            let source = TrustedSource::new(
                row.source_id.clone(),
                row.signer_id.clone(),
                row.public_key_hex.bytes(),
                row.plugin_ids.iter().cloned(),
            )
            .map_err(classify_package_error)?;
            sources.push(TrustSourceView {
                source_id: row.source_id,
                signer_id: row.signer_id,
                signer_key_sha256: source.public_key_sha256().clone(),
                plugin_ids: row.plugin_ids,
            });
            trusted.push(source);
        }
        Ok(Self {
            trust: TrustStore::new(trusted).map_err(classify_package_error)?,
            sources,
            descriptor_sha256: sha256_hex(&canonical),
        })
    }
    pub fn sources(&self) -> &[TrustSourceView] {
        &self.sources
    }
    pub fn descriptor_sha256(&self) -> &Sha256Hex {
        &self.descriptor_sha256
    }
}

/// Trusted native decision only. No serde/IPC or renderer reconstruction.
/// The desktop calls after its actual OS modal; this type is not an
/// independent attestation that a dialog occurred.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum NativeOwnerDecision {
    Approve,
    Deny,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeCatalogStamp {
    pub revision: String,
    pub state_sha256: Sha256Hex,
}
impl From<CatalogStamp> for NativeCatalogStamp {
    fn from(value: CatalogStamp) -> Self {
        Self {
            revision: value.revision.to_string(),
            state_sha256: value.state_sha256,
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeInventory {
    pub management_only: bool,
    pub session_id: String,
    pub status: InventoryStatus,
    pub stamp: Option<NativeCatalogStamp>,
    pub installed: Vec<MetadataSummary>,
    pub offers: Vec<MetadataSummary>,
    pub rollback_candidates: Vec<MetadataSummary>,
    pub trusted_sources: Vec<TrustSourceView>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeApplyReceipt {
    pub management_only: bool,
    pub outcome: ApplyOutcome,
    pub request_id: String,
    pub action: ManagerAction,
    pub plugin_id: PluginId,
    pub before_stamp: NativeCatalogStamp,
    pub after_stamp: Option<NativeCatalogStamp>,
    pub verified_after: Option<MetadataSummary>,
}
impl From<ApplyReceipt> for NativeApplyReceipt {
    fn from(value: ApplyReceipt) -> Self {
        Self {
            management_only: value.management_only,
            outcome: value.outcome,
            request_id: value.request_id,
            action: value.action,
            plugin_id: value.plugin_id,
            before_stamp: value.before_stamp.into(),
            after_stamp: value.after_stamp.map(Into::into),
            verified_after: value.verified_after,
        }
    }
}

fn exact_object<'a>(
    value: &'a Value,
    keys: &[&str],
) -> Result<&'a Map<String, Value>, ManagerError> {
    let object = value.as_object().ok_or(ManagerError::InvalidRequest)?;
    if object.len() != keys.len() || keys.iter().any(|k| !object.contains_key(*k)) {
        return Err(ManagerError::InvalidRequest);
    }
    Ok(object)
}
fn text<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a str, ManagerError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| value.len() <= 256)
        .ok_or(ManagerError::InvalidRequest)
}
fn opaque_id(text: &str) -> Result<String, ManagerError> {
    if !is_valid_opaque_id(text) {
        return Err(ManagerError::InvalidRequest);
    }
    Ok(text.to_owned())
}
fn uint(text: &str) -> Result<u64, ManagerError> {
    if text.is_empty() || text.len() > 20 {
        return Err(ManagerError::InvalidRequest);
    }
    let value = text
        .parse::<u64>()
        .map_err(|_| ManagerError::InvalidRequest)?;
    if value.to_string() != text {
        return Err(ManagerError::InvalidRequest);
    }
    Ok(value)
}
fn sha(text: &str) -> Result<Sha256Hex, ManagerError> {
    Sha256Hex::parse(text).map_err(|_| ManagerError::InvalidRequest)
}
fn optional_sha(value: &Value) -> Result<Option<Sha256Hex>, ManagerError> {
    if value.is_null() {
        Ok(None)
    } else {
        sha(value.as_str().ok_or(ManagerError::InvalidRequest)?).map(Some)
    }
}

pub fn decode_native_session_request(value: &Value) -> Result<String, ManagerError> {
    let object = exact_object(value, &["sessionId"])?;
    opaque_id(text(object, "sessionId")?)
}

pub struct NativeOfferRequest {
    session_id: String,
    source_id: SourceId,
}
impl NativeOfferRequest {
    pub fn decode(value: &Value) -> Result<Self, ManagerError> {
        let o = exact_object(value, &["sessionId", "sourceId"])?;
        Ok(Self {
            session_id: opaque_id(text(o, "sessionId")?)?,
            source_id: SourceId::parse(text(o, "sourceId")?)
                .map_err(|_| ManagerError::InvalidRequest)?,
        })
    }
}

pub struct NativeManagementRequest {
    session_id: String,
    request_id: String,
    stamp: CatalogStamp,
    action: ManagerAction,
    plugin_id: PluginId,
    previous: Option<Sha256Hex>,
    next: Option<Sha256Hex>,
}
impl NativeManagementRequest {
    pub fn decode(value: &Value) -> Result<Self, ManagerError> {
        let o = exact_object(
            value,
            &[
                "sessionId",
                "requestId",
                "revision",
                "stateSha256",
                "action",
                "pluginId",
                "expectedPreviousPackSha256",
                "proposedNextPackSha256",
            ],
        )?;
        let action = match text(o, "action")? {
            "install" => ManagerAction::Install,
            "update" => ManagerAction::Update,
            "disable" => ManagerAction::Disable,
            "reopen_inactive" => ManagerAction::ReopenInactive,
            "remove" => ManagerAction::Remove,
            "rollback" => ManagerAction::Rollback,
            _ => return Err(ManagerError::InvalidRequest),
        };
        Ok(Self {
            session_id: opaque_id(text(o, "sessionId")?)?,
            request_id: opaque_id(text(o, "requestId")?)?,
            stamp: CatalogStamp {
                revision: uint(text(o, "revision")?)?,
                state_sha256: sha(text(o, "stateSha256")?)?,
            },
            action,
            plugin_id: PluginId::parse(text(o, "pluginId")?)
                .map_err(|_| ManagerError::InvalidRequest)?,
            previous: optional_sha(&o["expectedPreviousPackSha256"])?,
            next: optional_sha(&o["proposedNextPackSha256"])?,
        })
    }
}

/// Retained actual manager-issued review. Native dialog reads exact view;
/// renderer cannot serialize a decision or reconstruct the staged challenge.
pub struct NativePluginReview(ReviewView);
impl NativePluginReview {
    pub fn view(&self) -> &ReviewView {
        &self.0
    }
}

pub struct NativeManagementSession {
    manager: PluginManager,
    owner: LocalOwner,
    trusted_sources: Vec<TrustSourceView>,
}
impl NativeManagementSession {
    /// The root is the trusted app-local profile child, never an IPC path.
    /// Explicit native trust review is consumed; no default/restore trust.
    pub fn open_reviewed(
        root: &Path,
        review: NativeTrustReview,
        decision: NativeOwnerDecision,
    ) -> Result<Self, ManagerError> {
        if decision != NativeOwnerDecision::Approve {
            return Err(ManagerError::Denied);
        }
        let (manager, owner) = PluginManager::open(root, review.trust, OfferCatalog::empty())?;
        Ok(Self {
            manager,
            owner,
            trusted_sources: review.sources,
        })
    }

    pub fn session_id(&self) -> &str {
        &self.owner.scope().session
    }
    /// Metadata-only rollback candidates belong to the very same leased
    /// catalog stamp as the installed inventory. Verify actual retained
    /// bytes and current trust; never infer or expose a candidate hash from
    /// an unverified catalog entry or a volatile offer.
    fn verified_rollback_candidates(&self, stamp: &CatalogStamp) -> Option<Vec<MetadataSummary>> {
        let snapshot = self.manager.store.snapshot().ok()?;
        if &snapshot.stamp() != stamp {
            return None;
        }
        let mut candidates = Vec::new();
        for (id, entry) in snapshot.entries() {
            if entry.state == InstallState::RemovedTombstone {
                continue;
            }
            let Some(record) = entry.rollback.as_ref() else {
                continue;
            };
            let meta = self
                .manager
                .store
                .inspect_verified_rollback_metadata(id, &self.manager.trust)
                .ok()?;
            if meta.catalog_stamp() != stamp
                || meta.state() != entry.state
                || meta.pack_sha256() != &record.pack_sha256
                || meta.pack_bytes() != record.pack_bytes
            {
                return None;
            }
            candidates.push(MetadataSummary::from_verified_metadata(&meta, entry.state));
        }
        if &self.manager.store.stamp().ok()? != stamp {
            return None;
        }
        Some(candidates)
    }
    pub fn inventory(&self) -> Result<NativeInventory, ManagerError> {
        let mut row = self.manager.inventory(&self.owner)?;
        let candidates = if row.status == InventoryStatus::Ready {
            row.stamp
                .as_ref()
                .and_then(|stamp| self.verified_rollback_candidates(stamp))
        } else {
            None
        };
        // A failed rollback verification must not leave a trusted-looking
        // partial inventory or any actionable candidate. No writes here.
        if candidates.is_none() {
            row.status = InventoryStatus::NeedsRecovery;
            row.stamp = None;
            row.installed.clear();
            row.offers.clear();
        }
        Ok(NativeInventory {
            management_only: row.management_only,
            session_id: row.scope.session,
            status: row.status,
            stamp: row.stamp.map(Into::into),
            installed: row.installed,
            offers: row.offers,
            rollback_candidates: candidates.unwrap_or_default(),
            trusted_sources: self.trusted_sources.clone(),
        })
    }

    fn require_ready(&self) -> Result<(), ManagerError> {
        let inventory = self.inventory()?;
        if inventory.status != InventoryStatus::Ready || inventory.stamp.is_none() {
            return Err(ManagerError::RecoveryRequired);
        }
        Ok(())
    }

    /// Check stale session/source before the actual native file chooser.
    pub fn check_offer_request(&self, request: &NativeOfferRequest) -> Result<(), ManagerError> {
        self.require_ready()?;
        if request.session_id != self.session_id() {
            return Err(ManagerError::Conflict);
        }
        if self.manager.trust.get(&request.source_id).is_none() {
            return Err(ManagerError::Unverified);
        }
        if self
            .manager
            .pending
            .as_ref()
            .is_some_and(|p| Instant::now() <= p.deadline)
        {
            return Err(ManagerError::Busy);
        }
        Ok(())
    }

    /// The native owner already selected the actual local file. Only public
    /// source/session comparison data came from IPC. Verify the real
    /// source key + signature + manifest/payload and retain volatile offer;
    /// no durable install, network, or execution here.
    pub fn import_selected_offer(
        &mut self,
        request: NativeOfferRequest,
        bytes: &[u8],
    ) -> Result<NativeInventory, ManagerError> {
        self.check_offer_request(&request)?;
        self.manager.pending = None;
        if bytes.len() > MAX_OFFER_BYTES {
            return Err(ManagerError::CapacityExceeded);
        }
        let offer = verify_package(&request.source_id, bytes, &self.manager.trust)
            .map_err(classify_package_error)?;
        let id = offer.manifest().id().clone();
        let mut total = offer.frame_bytes().len();
        for (other, existing) in &self.manager.offers.offers {
            if other != &id {
                total = total
                    .checked_add(existing.frame_bytes().len())
                    .ok_or(ManagerError::CapacityExceeded)?;
            }
        }
        if total > MAX_OFFER_BYTES
            || (!self.manager.offers.offers.contains_key(&id)
                && self.manager.offers.len() >= MAX_OFFERS)
        {
            return Err(ManagerError::CapacityExceeded);
        }
        self.manager.offers.offers.insert(id, offer);
        self.inventory()
    }

    pub fn stage(
        &mut self,
        request: NativeManagementRequest,
    ) -> Result<NativePluginReview, ManagerError> {
        if request.session_id != self.session_id() {
            return Err(ManagerError::Conflict);
        }
        self.require_ready()?;
        self.manager
            .stage_review(
                &self.owner,
                ReviewRequest {
                    scope: self.owner.scope().clone(),
                    request_id: request.request_id,
                    displayed_stamp: request.stamp,
                    action: request.action,
                    plugin_id: request.plugin_id,
                    expected_previous_pack_sha256: request.previous,
                    proposed_next_pack_sha256: request.next,
                },
            )
            .map(NativePluginReview)
    }

    /// After the actual native owner dialog, consume exact review and
    /// recheck owner/process/hash/deadline/catalog in the existing manager.
    /// A denied/unavailable dialog consumes review without a durable write.
    pub fn finish_reviewed(
        &mut self,
        review: NativePluginReview,
        decision: NativeOwnerDecision,
    ) -> Result<NativeApplyReceipt, ManagerError> {
        #[cfg(target_os = "linux")]
        {
            self.owner.verify_review(&review.0)?;
            // Re-verify all installed package bytes and this session's trusted
            // source after the native review. A changed object invalidates the
            // affirmative decision even if catalog revision is unchanged.
            let readiness = if decision == NativeOwnerDecision::Approve {
                self.require_ready()
            } else {
                Ok(())
            };
            let view = review.0;
            let confirmation = OwnerConfirmation {
                scope: view.detail.scope,
                request_id: view.detail.request_id,
                review_sha256: view.review_sha256,
                approved: decision == NativeOwnerDecision::Approve && readiness.is_ok(),
            };
            // Even a failed readiness check consumes the pending review.
            let applied = self.manager.apply_reviewed(&self.owner, confirmation);
            readiness?;
            applied.map(Into::into)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (review, decision);
            Err(ManagerError::UnsupportedPlatform)
        }
    }
    pub fn revoke(&mut self) {
        self.owner.revoke();
    }
}
