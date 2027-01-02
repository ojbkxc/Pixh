//! Process-local, management-only reviewed plugin catalog manager.
//!
//! Built directly on `plugin-contract` and `plugin-package` with zero WASM
//! execution, no network downloads, no daemon/listener, and no `Enable` or
//! `Activate` operation. On non-Linux platforms, opening the manager or
//! confirming on a terminal returns `ManagerError::UnsupportedPlatform`.

#[cfg(feature = "native-reviewed-management")]
pub mod native_management;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use plugin_contract::{
    Capability, PluginAbi, PluginId, PluginKind, PluginVersion, Sha256Hex, SignerId,
};
use plugin_package::{
    sha256_hex, verify_package, ApprovedInstallIntent, ApprovedRollbackIntent,
    ApprovedStateChangeIntent, CatalogSnapshot, CatalogStamp, InstallState, PackageError,
    PendingRecovery, PluginStore, SourceId, TrustStore, VerifiedMetadata, VerifiedPackage,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;

pub const MAX_OFFERS: usize = 64;
pub const MAX_OFFER_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_SESSION_REQUESTS: usize = 256;
pub const REVIEW_LIFETIME: Duration = Duration::from_secs(30);

/// Coarse redacted errors; never reflects raw paths, tokens, or payloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagerError {
    Unauthorized,
    InvalidRequest,
    Conflict,
    Expired,
    Denied,
    Busy,
    Unavailable,
    Unverified,
    CapacityExceeded,
    RecoveryRequired,
    UnsupportedPlatform,
    UnknownOutcome,
}

fn classify_package_error(err: PackageError) -> ManagerError {
    match err {
        PackageError::StoreBusy => ManagerError::Busy,
        PackageError::CapacityExceeded => ManagerError::CapacityExceeded,
        PackageError::UnsupportedPlatform => ManagerError::UnsupportedPlatform,
        PackageError::UnsafeOwner | PackageError::UnsafeDirectory => ManagerError::Unauthorized,
        PackageError::PendingRecoveryRequired
        | PackageError::CorruptCatalog
        | PackageError::MissingCatalogInNonEmptyRoot
        | PackageError::StorePoisoned => ManagerError::RecoveryRequired,
        PackageError::StaleCatalogStamp
        | PackageError::SignerKeyChanged
        | PackageError::SourceChanged
        | PackageError::KindOrAbiChanged
        | PackageError::RollbackOrDowngradeRejected
        | PackageError::SameVersionDifferentBytes
        | PackageError::NotInstalled
        | PackageError::AlreadyDisabled
        | PackageError::NotDisabled
        | PackageError::NoRollbackAvailable
        | PackageError::NoPendingRecovery => ManagerError::Conflict,
        PackageError::Contract(_)
        | PackageError::InvalidHeader
        | PackageError::FrameLengthMismatch
        | PackageError::PayloadDigestMismatch
        | PackageError::UntrustedSource
        | PackageError::UntrustedSigner
        | PackageError::PluginNotAllowedBySource
        | PackageError::InvalidPublicKey
        | PackageError::InvalidSignature
        | PackageError::DuplicateSource
        | PackageError::EmptyAllowlist
        | PackageError::ObjectMissingOrTampered => ManagerError::Unverified,
        PackageError::IoFailure => ManagerError::Unavailable,
    }
}

fn generate_nonce_hex() -> Result<String, ManagerError> {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 16];
    rng.fill(&mut bytes)
        .map_err(|_| ManagerError::Unavailable)?;
    if bytes == [0u8; 16] {
        return Err(ManagerError::Unavailable);
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(out)
}

fn is_valid_opaque_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && value.bytes().any(|b| b != b'0')
}

/// Process-local owner and session scope tokens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Scope {
    pub owner: String,
    pub session: String,
}

/// Non-serializable local owner capability minted only by `PluginManager::open`.
pub struct LocalOwner {
    scope: Scope,
    uid: u32,
    pid: u32,
    revoked: bool,
}

impl LocalOwner {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    pub fn revoke(&mut self) {
        self.revoked = true;
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked
    }

    #[cfg(target_os = "linux")]
    fn verify_review(&self, review: &ReviewView) -> Result<(), ManagerError> {
        if self.revoked || std::process::id() != self.pid || review.detail.scope != self.scope {
            return Err(ManagerError::Unauthorized);
        }
        if !review.detail.management_only
            || review.detail.ttl_ms != REVIEW_LIFETIME.as_millis() as u64
            || !is_valid_opaque_id(&review.detail.request_id)
            || !is_valid_opaque_id(&review.detail.challenge)
        {
            return Err(ManagerError::Conflict);
        }
        let encoded =
            serde_json::to_vec(&review.detail).map_err(|_| ManagerError::InvalidRequest)?;
        if sha256_hex(&encoded) != review.review_sha256 {
            return Err(ManagerError::Conflict);
        }
        Ok(())
    }

    /// Requires a real interactive Linux terminal on both stdin and stderr.
    /// Prints canonical review JSON and reads an exact `approve <sha>` or
    /// `cancel <sha>` line within `REVIEW_LIFETIME`.
    pub fn confirm_on_terminal(
        &self,
        review: &ReviewView,
    ) -> Result<OwnerConfirmation, ManagerError> {
        #[cfg(target_os = "linux")]
        {
            use std::io::{IsTerminal, Write};
            use std::os::fd::AsRawFd;

            if linux_uid()? != self.uid {
                return Err(ManagerError::Unauthorized);
            }
            self.verify_review(review)?;
            if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
                return Err(ManagerError::Unauthorized);
            }
            let mut stderr = std::io::stderr().lock();
            serde_json::to_writer(&mut stderr, review).map_err(|_| ManagerError::Unavailable)?;
            writeln!(
                &mut stderr,
                "\nType approve {} or cancel {} then Enter:",
                review.review_sha256.as_str(),
                review.review_sha256.as_str()
            )
            .map_err(|_| ManagerError::Unavailable)?;
            stderr.flush().map_err(|_| ManagerError::Unavailable)?;

            let stdin = std::io::stdin().lock();
            let line = linux_read_confirmation_line(stdin.as_raw_fd(), REVIEW_LIFETIME)?;
            let text = std::str::from_utf8(&line).map_err(|_| ManagerError::Denied)?;
            let approved = parse_confirmation_line(text, review.review_sha256.as_str())?;
            Ok(OwnerConfirmation {
                scope: self.scope.clone(),
                request_id: review.detail.request_id.clone(),
                review_sha256: review.review_sha256.clone(),
                approved,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (review, self.uid);
            Err(ManagerError::UnsupportedPlatform)
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn confirm_for_test(
        &self,
        review: &ReviewView,
        approved: bool,
    ) -> Result<OwnerConfirmation, ManagerError> {
        self.verify_review(review)?;
        Ok(OwnerConfirmation {
            scope: self.scope.clone(),
            request_id: review.detail.request_id.clone(),
            review_sha256: review.review_sha256.clone(),
            approved,
        })
    }
}

/// Opaque move-only confirmation token; never `Clone`, never `Deserialize`.
pub struct OwnerConfirmation {
    scope: Scope,
    request_id: String,
    review_sha256: Sha256Hex,
    approved: bool,
}

#[cfg(target_os = "linux")]
fn linux_uid() -> Result<u32, ManagerError> {
    // SAFETY: POSIX `getuid` and `geteuid` take no pointers and cannot fail.
    let (ruid, euid) = unsafe { (libc::getuid(), libc::geteuid()) };
    if ruid != euid || euid == 0 {
        return Err(ManagerError::Unauthorized);
    }
    Ok(euid)
}

#[cfg(target_os = "linux")]
fn linux_read_confirmation_line(fd: i32, timeout: Duration) -> Result<Vec<u8>, ManagerError> {
    let deadline = Instant::now() + timeout;
    let mut out = Vec::with_capacity(128);
    while out.len() < 128 {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(ManagerError::Expired)?;
        let timeout_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` points to a single initialized `pollfd`.
        let ready = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(ManagerError::Unavailable);
        }
        if ready == 0 {
            return Err(ManagerError::Expired);
        }
        let mut byte = 0u8;
        // SAFETY: `&mut byte` is a valid 1-byte writable buffer.
        let n = unsafe { libc::read(fd, (&mut byte as *mut u8).cast(), 1) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(ManagerError::Unavailable);
        }
        if n == 0 {
            return Err(ManagerError::Denied);
        }
        if byte == b'\n' {
            if out.last() == Some(&b'\r') {
                out.pop();
            }
            return Ok(out);
        }
        out.push(byte);
    }
    Err(ManagerError::InvalidRequest)
}

#[cfg(any(target_os = "linux", test))]
fn parse_confirmation_line(line: &str, expected_sha: &str) -> Result<bool, ManagerError> {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix("approve ") {
        if rest == expected_sha {
            return Ok(true);
        }
        return Err(ManagerError::Conflict);
    }
    if let Some(rest) = trimmed.strip_prefix("cancel ") {
        if rest == expected_sha {
            return Ok(false);
        }
        return Err(ManagerError::Conflict);
    }
    Err(ManagerError::Denied)
}

/// Bounded in-memory catalog of cryptographically verified signed `.piwp` offers.
pub struct OfferCatalog {
    offers: BTreeMap<PluginId, VerifiedPackage>,
}

impl OfferCatalog {
    pub fn empty() -> Self {
        Self {
            offers: BTreeMap::new(),
        }
    }

    pub fn from_signed_offers(
        raw_offers: &[(SourceId, Vec<u8>)],
        trust: &TrustStore,
    ) -> Result<Self, ManagerError> {
        if raw_offers.len() > MAX_OFFERS {
            return Err(ManagerError::CapacityExceeded);
        }
        let mut total_bytes = 0usize;
        let mut offers = BTreeMap::new();
        for (source_id, bytes) in raw_offers {
            total_bytes = total_bytes
                .checked_add(bytes.len())
                .ok_or(ManagerError::CapacityExceeded)?;
            if total_bytes > MAX_OFFER_BYTES {
                return Err(ManagerError::CapacityExceeded);
            }
            let verified =
                verify_package(source_id, bytes, trust).map_err(classify_package_error)?;
            let id = verified.manifest().id().clone();
            if offers.contains_key(&id) {
                return Err(ManagerError::Conflict);
            }
            offers.insert(id, verified);
        }
        Ok(Self { offers })
    }

    pub fn len(&self) -> usize {
        self.offers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.offers.is_empty()
    }

    fn get(&self, id: &PluginId) -> Option<&VerifiedPackage> {
        self.offers.get(id)
    }

    fn summaries(&self) -> Vec<MetadataSummary> {
        self.offers
            .values()
            .map(MetadataSummary::from_offer)
            .collect()
    }
}

/// Management-only actions. Intentionally excludes `Enable` and `Activate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagerAction {
    Install,
    Update,
    Disable,
    ReopenInactive,
    Remove,
    Rollback,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewRequest {
    pub scope: Scope,
    pub request_id: String,
    pub displayed_stamp: CatalogStamp,
    pub action: ManagerAction,
    pub plugin_id: PluginId,
    pub expected_previous_pack_sha256: Option<Sha256Hex>,
    pub proposed_next_pack_sha256: Option<Sha256Hex>,
}

/// Public/approved metadata only; contains no secrets and no payload bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MetadataSummary {
    pub plugin_id: PluginId,
    pub kind: PluginKind,
    pub abi: PluginAbi,
    pub version: PluginVersion,
    pub source_id: SourceId,
    pub signer_id: SignerId,
    pub signer_key_sha256: Sha256Hex,
    pub state: Option<InstallState>,
    pub pack_sha256: Sha256Hex,
    pub manifest_sha256: Sha256Hex,
    pub payload_sha256: Sha256Hex,
    pub pack_bytes: u64,
    pub required_capabilities: Vec<Capability>,
    pub optional_capabilities: Vec<Capability>,
}

impl MetadataSummary {
    fn from_verified_metadata(meta: &VerifiedMetadata, state_override: InstallState) -> Self {
        let m = meta.manifest();
        Self {
            plugin_id: m.id().clone(),
            kind: m.kind(),
            abi: m.abi(),
            version: m.version().clone(),
            source_id: meta.source_id().clone(),
            signer_id: m.signer_id().clone(),
            signer_key_sha256: meta.signer_key_sha256().clone(),
            state: Some(state_override),
            pack_sha256: meta.pack_sha256().clone(),
            manifest_sha256: meta.manifest_sha256().clone(),
            payload_sha256: m.payload_sha256().clone(),
            pack_bytes: meta.pack_bytes(),
            required_capabilities: m.required_capabilities().to_vec(),
            optional_capabilities: m.optional_capabilities().to_vec(),
        }
    }

    fn from_offer(pkg: &VerifiedPackage) -> Self {
        let m = pkg.manifest();
        Self {
            plugin_id: m.id().clone(),
            kind: m.kind(),
            abi: m.abi(),
            version: m.version().clone(),
            source_id: pkg.source_id().clone(),
            signer_id: m.signer_id().clone(),
            signer_key_sha256: pkg.signer_key_sha256().clone(),
            state: None,
            pack_sha256: pkg.pack_sha256().clone(),
            manifest_sha256: pkg.manifest_sha256().clone(),
            payload_sha256: m.payload_sha256().clone(),
            pack_bytes: pkg.frame_bytes().len() as u64,
            required_capabilities: m.required_capabilities().to_vec(),
            optional_capabilities: m.optional_capabilities().to_vec(),
        }
    }

    fn from_offer_with_state(pkg: &VerifiedPackage, state: InstallState) -> Self {
        let mut s = Self::from_offer(pkg);
        s.state = Some(state);
        s
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CapabilityDiff {
    pub added_required: Vec<Capability>,
    pub removed_required: Vec<Capability>,
    pub added_optional: Vec<Capability>,
    pub removed_optional: Vec<Capability>,
}

impl CapabilityDiff {
    fn compute(before: Option<&MetadataSummary>, after: Option<&MetadataSummary>) -> Self {
        let diff_vec = |b: &[Capability], a: &[Capability]| -> (Vec<Capability>, Vec<Capability>) {
            let bs: BTreeSet<Capability> = b.iter().copied().collect();
            let as_: BTreeSet<Capability> = a.iter().copied().collect();
            (
                as_.difference(&bs).copied().collect(),
                bs.difference(&as_).copied().collect(),
            )
        };
        let b_req = before
            .map(|m| m.required_capabilities.as_slice())
            .unwrap_or(&[]);
        let a_req = after
            .map(|m| m.required_capabilities.as_slice())
            .unwrap_or(&[]);
        let b_opt = before
            .map(|m| m.optional_capabilities.as_slice())
            .unwrap_or(&[]);
        let a_opt = after
            .map(|m| m.optional_capabilities.as_slice())
            .unwrap_or(&[]);
        let (added_required, removed_required) = diff_vec(b_req, a_req);
        let (added_optional, removed_optional) = diff_vec(b_opt, a_opt);
        Self {
            added_required,
            removed_required,
            added_optional,
            removed_optional,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewDetail {
    pub management_only: bool,
    pub ttl_ms: u64,
    pub scope: Scope,
    pub request_id: String,
    pub challenge: String,
    pub action: ManagerAction,
    pub plugin_id: PluginId,
    pub before_stamp: CatalogStamp,
    pub expected_after_stamp: CatalogStamp,
    pub before: Option<MetadataSummary>,
    pub after: Option<MetadataSummary>,
    pub capability_diff: CapabilityDiff,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReviewView {
    pub detail: ReviewDetail,
    pub review_sha256: Sha256Hex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InventoryStatus {
    Ready,
    NeedsRecovery,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InventoryView {
    pub management_only: bool,
    pub scope: Scope,
    pub status: InventoryStatus,
    pub stamp: Option<CatalogStamp>,
    pub installed: Vec<MetadataSummary>,
    pub offers: Vec<MetadataSummary>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyOutcome {
    Applied,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ApplyReceipt {
    pub management_only: bool,
    pub outcome: ApplyOutcome,
    pub request_id: String,
    pub action: ManagerAction,
    pub plugin_id: PluginId,
    pub before_stamp: CatalogStamp,
    pub after_stamp: Option<CatalogStamp>,
    pub verified_after: Option<MetadataSummary>,
}

struct PendingReview {
    view: ReviewView,
    deadline: Instant,
    expected_previous_pack_sha256: Option<Sha256Hex>,
}

/// Single-authority, management-only plugin catalog manager.
pub struct PluginManager {
    scope: Scope,
    uid: u32,
    pid: u32,
    store: PluginStore,
    trust: TrustStore,
    offers: OfferCatalog,
    seen_requests: BTreeSet<String>,
    pending: Option<PendingReview>,
}

impl PluginManager {
    pub fn open(
        root: &std::path::Path,
        trust: TrustStore,
        offers: OfferCatalog,
    ) -> Result<(Self, LocalOwner), ManagerError> {
        #[cfg(target_os = "linux")]
        {
            let uid = linux_uid()?;
            let pid = std::process::id();
            let store = PluginStore::open(root).map_err(classify_package_error)?;
            let scope = Scope {
                owner: generate_nonce_hex()?,
                session: generate_nonce_hex()?,
            };
            let owner = LocalOwner {
                scope: scope.clone(),
                uid,
                pid,
                revoked: false,
            };
            let manager = Self {
                scope,
                uid,
                pid,
                store,
                trust,
                offers,
                seen_requests: BTreeSet::new(),
                pending: None,
            };
            Ok((manager, owner))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (root, trust, offers, generate_nonce_hex);
            Err(ManagerError::UnsupportedPlatform)
        }
    }

    fn verify_owner(&self, owner: &LocalOwner) -> Result<(), ManagerError> {
        #[cfg(target_os = "linux")]
        {
            if linux_uid()? != self.uid {
                return Err(ManagerError::Unauthorized);
            }
        }
        if owner.revoked
            || owner.uid != self.uid
            || owner.pid != self.pid
            || std::process::id() != self.pid
            || owner.scope != self.scope
        {
            return Err(ManagerError::Unauthorized);
        }
        Ok(())
    }

    pub fn pending_recovery(
        &self,
        owner: &LocalOwner,
    ) -> Result<Option<PendingRecovery>, ManagerError> {
        self.verify_owner(owner)?;
        Ok(self.store.pending_recovery().cloned())
    }

    pub fn discard_pending_recovery(
        &mut self,
        owner: &LocalOwner,
        expected: &PendingRecovery,
    ) -> Result<CatalogStamp, ManagerError> {
        self.verify_owner(owner)?;
        self.pending = None;
        self.store
            .discard_unpublished(expected)
            .map_err(classify_package_error)
    }

    /// Reads authoritative installed/disabled entries without exposing payloads.
    /// Returns `NeedsRecovery` with empty rows on pending recovery, tamper, or
    /// revoked trust so damaged state is never presented as `Ready`.
    pub fn inventory(&self, owner: &LocalOwner) -> Result<InventoryView, ManagerError> {
        self.verify_owner(owner)?;
        let needs_recovery = |scope: Scope| InventoryView {
            management_only: true,
            scope,
            status: InventoryStatus::NeedsRecovery,
            stamp: None,
            installed: Vec::new(),
            offers: Vec::new(),
        };
        if self.store.pending_recovery().is_some() {
            return Ok(needs_recovery(self.scope.clone()));
        }
        let snapshot = match self.store.snapshot() {
            Ok(s) => s,
            Err(_) => return Ok(needs_recovery(self.scope.clone())),
        };
        let mut installed = Vec::new();
        for (id, entry) in snapshot.entries() {
            if entry.state == InstallState::RemovedTombstone {
                continue;
            }
            let meta = match self.store.inspect_verified_metadata(id, &self.trust) {
                Ok(m) => m,
                Err(_) => return Ok(needs_recovery(self.scope.clone())),
            };
            installed.push(MetadataSummary::from_verified_metadata(&meta, entry.state));
        }
        Ok(InventoryView {
            management_only: true,
            scope: self.scope.clone(),
            status: InventoryStatus::Ready,
            stamp: Some(snapshot.stamp()),
            installed,
            offers: self.offers.summaries(),
        })
    }

    /// Dry-runs a requested management transition against the current catalog
    /// and stages a one-shot 30-second review challenge. Performs zero writes.
    pub fn stage_review(
        &mut self,
        owner: &LocalOwner,
        request: ReviewRequest,
    ) -> Result<ReviewView, ManagerError> {
        self.verify_owner(owner)?;
        if request.scope != self.scope {
            return Err(ManagerError::Unauthorized);
        }
        if !is_valid_opaque_id(&request.request_id) {
            return Err(ManagerError::InvalidRequest);
        }
        if self.seen_requests.contains(&request.request_id) {
            return Err(ManagerError::Conflict);
        }
        if self.seen_requests.len() >= MAX_SESSION_REQUESTS {
            return Err(ManagerError::CapacityExceeded);
        }
        if let Some(ref existing) = self.pending {
            if Instant::now() <= existing.deadline {
                return Err(ManagerError::Busy);
            }
            self.pending = None;
        }
        if self.store.pending_recovery().is_some() {
            return Err(ManagerError::RecoveryRequired);
        }
        let snapshot: &CatalogSnapshot = self.store.snapshot().map_err(classify_package_error)?;
        let before_stamp = snapshot.stamp();
        if request.displayed_stamp != before_stamp {
            return Err(ManagerError::Conflict);
        }

        let entry = snapshot.entry(&request.plugin_id);
        let (next_snapshot, before, after, expected_prev) = match request.action {
            ManagerAction::Install => {
                if let Some(existing) = entry {
                    if existing.state != InstallState::RemovedTombstone {
                        return Err(ManagerError::Conflict);
                    }
                }
                if request.expected_previous_pack_sha256.is_some() {
                    return Err(ManagerError::Conflict);
                }
                let offer = self
                    .offers
                    .get(&request.plugin_id)
                    .ok_or(ManagerError::InvalidRequest)?;
                if request.proposed_next_pack_sha256.as_ref() != Some(offer.pack_sha256()) {
                    return Err(ManagerError::Conflict);
                }
                let next = snapshot
                    .plan_install_or_update(offer)
                    .map_err(classify_package_error)?;
                let after_state = next
                    .entry(&request.plugin_id)
                    .ok_or(ManagerError::Conflict)?
                    .state;
                (
                    next,
                    None,
                    Some(MetadataSummary::from_offer_with_state(offer, after_state)),
                    None,
                )
            }
            ManagerAction::Update => {
                let existing = entry.ok_or(ManagerError::Conflict)?;
                if existing.state == InstallState::RemovedTombstone {
                    return Err(ManagerError::Conflict);
                }
                let prev_meta = self
                    .store
                    .inspect_verified_metadata(&request.plugin_id, &self.trust)
                    .map_err(classify_package_error)?;
                if request.expected_previous_pack_sha256.as_ref() != Some(prev_meta.pack_sha256()) {
                    return Err(ManagerError::Conflict);
                }
                let offer = self
                    .offers
                    .get(&request.plugin_id)
                    .ok_or(ManagerError::InvalidRequest)?;
                if request.proposed_next_pack_sha256.as_ref() != Some(offer.pack_sha256()) {
                    return Err(ManagerError::Conflict);
                }
                let next = snapshot
                    .plan_install_or_update(offer)
                    .map_err(classify_package_error)?;
                let after_state = next
                    .entry(&request.plugin_id)
                    .ok_or(ManagerError::Conflict)?
                    .state;
                let prev_sha = prev_meta.pack_sha256().clone();
                (
                    next,
                    Some(MetadataSummary::from_verified_metadata(
                        &prev_meta,
                        existing.state,
                    )),
                    Some(MetadataSummary::from_offer_with_state(offer, after_state)),
                    Some(prev_sha),
                )
            }
            ManagerAction::Disable => {
                let existing = entry.ok_or(ManagerError::Conflict)?;
                if existing.state != InstallState::InstalledInactive
                    || request.proposed_next_pack_sha256.is_some()
                {
                    return Err(ManagerError::Conflict);
                }
                let prev_meta = self
                    .store
                    .inspect_verified_metadata(&request.plugin_id, &self.trust)
                    .map_err(classify_package_error)?;
                if request.expected_previous_pack_sha256.as_ref() != Some(prev_meta.pack_sha256()) {
                    return Err(ManagerError::Conflict);
                }
                let next = snapshot
                    .plan_disable(&request.plugin_id)
                    .map_err(classify_package_error)?;
                let prev_sha = prev_meta.pack_sha256().clone();
                (
                    next,
                    Some(MetadataSummary::from_verified_metadata(
                        &prev_meta,
                        InstallState::InstalledInactive,
                    )),
                    Some(MetadataSummary::from_verified_metadata(
                        &prev_meta,
                        InstallState::Disabled,
                    )),
                    Some(prev_sha),
                )
            }
            ManagerAction::ReopenInactive => {
                let existing = entry.ok_or(ManagerError::Conflict)?;
                if existing.state != InstallState::Disabled
                    || request.proposed_next_pack_sha256.is_some()
                {
                    return Err(ManagerError::Conflict);
                }
                let prev_meta = self
                    .store
                    .inspect_verified_metadata(&request.plugin_id, &self.trust)
                    .map_err(classify_package_error)?;
                if request.expected_previous_pack_sha256.as_ref() != Some(prev_meta.pack_sha256()) {
                    return Err(ManagerError::Conflict);
                }
                let next = snapshot
                    .plan_reopen_inactive(&request.plugin_id)
                    .map_err(classify_package_error)?;
                let prev_sha = prev_meta.pack_sha256().clone();
                (
                    next,
                    Some(MetadataSummary::from_verified_metadata(
                        &prev_meta,
                        InstallState::Disabled,
                    )),
                    Some(MetadataSummary::from_verified_metadata(
                        &prev_meta,
                        InstallState::InstalledInactive,
                    )),
                    Some(prev_sha),
                )
            }
            ManagerAction::Remove => {
                let existing = entry.ok_or(ManagerError::Conflict)?;
                if existing.state == InstallState::RemovedTombstone
                    || request.proposed_next_pack_sha256.is_some()
                {
                    return Err(ManagerError::Conflict);
                }
                let prev_meta = self
                    .store
                    .inspect_verified_metadata(&request.plugin_id, &self.trust)
                    .map_err(classify_package_error)?;
                if request.expected_previous_pack_sha256.as_ref() != Some(prev_meta.pack_sha256()) {
                    return Err(ManagerError::Conflict);
                }
                let next = snapshot
                    .plan_remove(&request.plugin_id)
                    .map_err(classify_package_error)?;
                let prev_sha = prev_meta.pack_sha256().clone();
                (
                    next,
                    Some(MetadataSummary::from_verified_metadata(
                        &prev_meta,
                        existing.state,
                    )),
                    None,
                    Some(prev_sha),
                )
            }
            ManagerAction::Rollback => {
                let existing = entry.ok_or(ManagerError::Conflict)?;
                if existing.state == InstallState::RemovedTombstone {
                    return Err(ManagerError::Conflict);
                }
                let prev_meta = self
                    .store
                    .inspect_verified_metadata(&request.plugin_id, &self.trust)
                    .map_err(classify_package_error)?;
                let rb_meta = self
                    .store
                    .inspect_verified_rollback_metadata(&request.plugin_id, &self.trust)
                    .map_err(classify_package_error)?;
                if request.expected_previous_pack_sha256.as_ref() != Some(prev_meta.pack_sha256())
                    || request.proposed_next_pack_sha256.as_ref() != Some(rb_meta.pack_sha256())
                {
                    return Err(ManagerError::Conflict);
                }
                let (next, _) = snapshot
                    .plan_rollback(&request.plugin_id)
                    .map_err(classify_package_error)?;
                let prev_sha = prev_meta.pack_sha256().clone();
                (
                    next,
                    Some(MetadataSummary::from_verified_metadata(
                        &prev_meta,
                        existing.state,
                    )),
                    Some(MetadataSummary::from_verified_metadata(
                        &rb_meta,
                        existing.state,
                    )),
                    Some(prev_sha),
                )
            }
        };

        let expected_after_stamp = next_snapshot.stamp();
        let capability_diff = CapabilityDiff::compute(before.as_ref(), after.as_ref());
        let detail = ReviewDetail {
            management_only: true,
            ttl_ms: REVIEW_LIFETIME.as_millis() as u64,
            scope: self.scope.clone(),
            request_id: request.request_id.clone(),
            challenge: generate_nonce_hex()?,
            action: request.action,
            plugin_id: request.plugin_id,
            before_stamp,
            expected_after_stamp,
            before,
            after,
            capability_diff,
        };
        let encoded = serde_json::to_vec(&detail).map_err(|_| ManagerError::Unavailable)?;
        let review_sha256 = sha256_hex(&encoded);
        let view = ReviewView {
            detail,
            review_sha256,
        };
        self.seen_requests.insert(request.request_id);
        self.pending = Some(PendingReview {
            view: view.clone(),
            deadline: Instant::now() + REVIEW_LIFETIME,
            expected_previous_pack_sha256: expected_prev,
        });
        Ok(view)
    }

    /// Consumes the staged review challenge unconditionally and applies the
    /// exact reviewed store operation if approved, unexpired, and uncontested.
    /// Performs authoritative post-commit readback verification.
    pub fn apply_reviewed(
        &mut self,
        owner: &LocalOwner,
        confirmation: OwnerConfirmation,
    ) -> Result<ApplyReceipt, ManagerError> {
        self.verify_owner(owner)?;
        // Always consume the pending review so retries/replays cannot re-run it.
        let staged = self.pending.take().ok_or(ManagerError::Conflict)?;
        if Instant::now() > staged.deadline {
            return Err(ManagerError::Expired);
        }
        let d = &staged.view.detail;
        if confirmation.scope != d.scope
            || confirmation.request_id != d.request_id
            || confirmation.review_sha256 != staged.view.review_sha256
        {
            return Err(ManagerError::Conflict);
        }
        if !confirmation.approved {
            return Err(ManagerError::Denied);
        }
        let current_stamp = self.store.stamp().map_err(classify_package_error)?;
        if current_stamp != d.before_stamp {
            return Err(ManagerError::Conflict);
        }

        let store_res = match d.action {
            ManagerAction::Install | ManagerAction::Update => {
                let offer = self
                    .offers
                    .get(&d.plugin_id)
                    .ok_or(ManagerError::InvalidRequest)?;
                let approved_new = d
                    .after
                    .as_ref()
                    .ok_or(ManagerError::Conflict)?
                    .pack_sha256
                    .clone();
                let intent = ApprovedInstallIntent {
                    before_stamp: d.before_stamp.clone(),
                    expected_current_pack_sha256: staged.expected_previous_pack_sha256,
                    approved_new_pack_sha256: approved_new,
                };
                self.store.install_or_update(offer, &intent)
            }
            ManagerAction::Disable => self.store.disable(&ApprovedStateChangeIntent {
                before_stamp: d.before_stamp.clone(),
                plugin_id: d.plugin_id.clone(),
            }),
            ManagerAction::ReopenInactive => {
                self.store.reopen_inactive(&ApprovedStateChangeIntent {
                    before_stamp: d.before_stamp.clone(),
                    plugin_id: d.plugin_id.clone(),
                })
            }
            ManagerAction::Remove => self.store.remove(&ApprovedStateChangeIntent {
                before_stamp: d.before_stamp.clone(),
                plugin_id: d.plugin_id.clone(),
            }),
            ManagerAction::Rollback => {
                let prev_sha = staged
                    .expected_previous_pack_sha256
                    .ok_or(ManagerError::Conflict)?;
                let rb_sha = d
                    .after
                    .as_ref()
                    .ok_or(ManagerError::Conflict)?
                    .pack_sha256
                    .clone();
                self.store.rollback(
                    &ApprovedRollbackIntent {
                        before_stamp: d.before_stamp.clone(),
                        plugin_id: d.plugin_id.clone(),
                        expected_current_pack_sha256: prev_sha,
                        expected_rollback_pack_sha256: rb_sha,
                    },
                    &self.trust,
                )
            }
        };

        let receipt = match store_res {
            Ok(r) => r,
            Err(PackageError::StorePoisoned) => {
                return Ok(ApplyReceipt {
                    management_only: true,
                    outcome: ApplyOutcome::Unknown,
                    request_id: d.request_id.clone(),
                    action: d.action,
                    plugin_id: d.plugin_id.clone(),
                    before_stamp: d.before_stamp.clone(),
                    after_stamp: None,
                    verified_after: None,
                });
            }
            Err(e) => return Err(classify_package_error(e)),
        };

        let unknown = || ApplyReceipt {
            management_only: true,
            outcome: ApplyOutcome::Unknown,
            request_id: d.request_id.clone(),
            action: d.action,
            plugin_id: d.plugin_id.clone(),
            before_stamp: d.before_stamp.clone(),
            after_stamp: Some(receipt.after_stamp.clone()),
            verified_after: None,
        };

        if receipt.before_stamp != d.before_stamp || receipt.after_stamp != d.expected_after_stamp {
            return Ok(unknown());
        }
        let Ok(readback_stamp) = self.store.stamp() else {
            return Ok(unknown());
        };
        if readback_stamp != d.expected_after_stamp {
            return Ok(unknown());
        }

        let verified_after = if d.action == ManagerAction::Remove {
            let Ok(snap) = self.store.snapshot() else {
                return Ok(unknown());
            };
            match snap.entry(&d.plugin_id) {
                Some(entry) if entry.state == InstallState::RemovedTombstone => None,
                _ => return Ok(unknown()),
            }
        } else {
            let Ok(meta) = self
                .store
                .inspect_verified_metadata(&d.plugin_id, &self.trust)
            else {
                return Ok(unknown());
            };
            let summary = MetadataSummary::from_verified_metadata(&meta, receipt.state);
            if Some(&summary) != d.after.as_ref() {
                return Ok(unknown());
            }
            Some(summary)
        };

        Ok(ApplyReceipt {
            management_only: true,
            outcome: ApplyOutcome::Applied,
            request_id: d.request_id.clone(),
            action: d.action,
            plugin_id: d.plugin_id.clone(),
            before_stamp: d.before_stamp.clone(),
            after_stamp: Some(readback_stamp),
            verified_after,
        })
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn expire_pending_for_test(&mut self) {
        if let Some(ref mut pending) = self.pending {
            pending.deadline = Instant::now() - Duration::from_secs(1);
        }
    }
}

#[cfg(test)]
mod tests;
