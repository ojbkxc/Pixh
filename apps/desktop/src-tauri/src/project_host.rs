//! Native-only volatile project host. Ordinary builds do not register it.
//! Explicit Linux candidate uses protected native choose/approval; the
//! renderer never supplies paths. Test-only synthetic chooser is separate.
#[cfg(not(all(target_os = "windows", feature = "native-windows-project-product")))]
use pixh_project::ProjectGrant;
use pixh_project::{
    AccessRequest, CurrentWorkspace, DirectoryListing, EntryKind, Error as ProjectError,
    MAX_PATH_BYTES, MAX_PATH_COMPONENTS, TextFile,
};
#[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
use pixh_project::{ProjectGrantCustody, ProjectGrantUse};
#[cfg(all(target_os = "windows", feature = "native-windows-project-product"))]
use pixh_project::{WindowsOwnedGrant as ProjectGrant, WindowsPendingGrant, WindowsProjectsArea};
use pixh_store::HostSnapshot;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{
        Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(all(
    target_os = "linux",
    feature = "native-project-local-product",
    not(feature = "native-project-worker-product")
))]
#[path = "project_local_product.rs"]
#[allow(dead_code)] // Dormant native owner until explicit C5 startup/worker integration.
pub(crate) mod local_product;
#[cfg(all(
    target_os = "linux",
    feature = "native-project-local-tool-boundary",
    not(feature = "native-project-worker-product")
))]
#[path = "project_local_tool.rs"]
pub(crate) mod local_tool;
#[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
#[path = "project_worker_product.rs"]
pub(crate) mod worker_product;

const MAX_REVISION: u64 = 9_007_199_254_740_991;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostError {
    Refused,
    ScopeChanged,
    Busy,
    Unavailable,
    UnsupportedPlatform,
    UnsafePath,
    Changed,
    TooLarge,
    TooManyEntries,
    NonText,
}

impl From<ProjectError> for HostError {
    fn from(error: ProjectError) -> Self {
        match error {
            ProjectError::InvalidScope | ProjectError::InvalidPath => Self::Refused,
            ProjectError::ScopeMismatch => Self::ScopeChanged,
            ProjectError::UnsafePath => Self::UnsafePath,
            ProjectError::Changed => Self::Changed,
            ProjectError::TooLarge => Self::TooLarge,
            ProjectError::TooManyEntries => Self::TooManyEntries,
            ProjectError::NonText | ProjectError::NotTextFile => Self::NonText,
            ProjectError::UnsupportedPlatform => Self::UnsupportedPlatform,
            ProjectError::NotDirectory | ProjectError::Unavailable => Self::Unavailable,
        }
    }
}

/// Call only inside native code from a genuine, owned OS dialog selection
/// plus explicit user approval of read-only use. The actual native adapter
/// must also prove the chosen root is not a broad user/system location,
/// private app profile, or forbidden mounted alias. This type is not
/// serializable/deserializable and must never be constructed from IPC.
#[cfg(all(
    test,
    not(any(
        feature = "native-project-product",
        feature = "native-windows-project-product"
    ))
))]
pub(crate) struct NativeApprovedSelection {
    path: PathBuf,
}

#[cfg(all(
    test,
    not(any(
        feature = "native-project-product",
        feature = "native-windows-project-product"
    ))
))]
impl NativeApprovedSelection {
    pub(crate) fn from_confirmed_native_picker(path: PathBuf) -> Self {
        Self { path }
    }
}

#[cfg(all(
    test,
    not(any(
        feature = "native-project-product",
        feature = "native-windows-project-product"
    ))
))]
pub(crate) enum NativePickerResult {
    Denied,
    Approved(NativeApprovedSelection),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ScopeRequest {
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GrantRequest {
    grant_id: String,
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PathRequest {
    grant_id: String,
    workspace_id: String,
    workspace_epoch: String,
    expected_revision: u64,
    components: Vec<String>,
}

#[derive(Clone, Copy)]
struct ScopeKey {
    workspace_id: u64,
    workspace_epoch: u64,
    expected_revision: u64,
}

fn positive_decimal(value: &str) -> Option<u64> {
    if value.is_empty() || value.len() > 20 || value.starts_with('0') {
        return None;
    }
    let parsed = value.parse::<u64>().ok()?;
    (parsed != 0 && parsed.to_string() == value).then_some(parsed)
}

fn scope_key(workspace: &str, epoch: &str, revision: u64) -> Result<ScopeKey, HostError> {
    if revision > MAX_REVISION {
        return Err(HostError::Refused);
    }
    Ok(ScopeKey {
        workspace_id: positive_decimal(workspace).ok_or(HostError::Refused)?,
        workspace_epoch: positive_decimal(epoch).ok_or(HostError::Refused)?,
        expected_revision: revision,
    })
}

// Validate bounded fields before cloning/deserializing the native request
// value. Strict DTOs independently reject unknown/missing keys. This is
// not a generic request transport or filesystem-authority decoder.
fn decode<T: DeserializeOwned>(value: &Value, grant: bool, path: bool) -> Result<T, HostError> {
    let object = value.as_object().ok_or(HostError::Refused)?;
    let expected = 3 + usize::from(grant) + usize::from(path);
    if object.len() != expected {
        return Err(HostError::Refused);
    }
    for key in ["workspaceId", "workspaceEpoch"] {
        if object
            .get(key)
            .and_then(Value::as_str)
            .is_none_or(|s| positive_decimal(s).is_none())
        {
            return Err(HostError::Refused);
        }
    }
    if object
        .get("expectedRevision")
        .and_then(Value::as_u64)
        .is_none_or(|r| r > MAX_REVISION)
    {
        return Err(HostError::Refused);
    }
    if grant
        && object
            .get("grantId")
            .and_then(Value::as_str)
            .is_none_or(|s| positive_decimal(s).is_none())
    {
        return Err(HostError::Refused);
    }
    if path {
        let components = object
            .get("components")
            .and_then(Value::as_array)
            .ok_or(HostError::Refused)?;
        if components.len() > MAX_PATH_COMPONENTS {
            return Err(HostError::Refused);
        }
        let mut total = components.len().saturating_sub(1);
        for part in components {
            let text = part.as_str().ok_or(HostError::Refused)?;
            if text.is_empty() || text.len() > 255 {
                return Err(HostError::Refused);
            }
            total = total.checked_add(text.len()).ok_or(HostError::Refused)?;
        }
        if total > MAX_PATH_BYTES {
            return Err(HostError::Refused);
        }
    }
    serde_json::from_value(value.clone()).map_err(|_| HostError::Refused)
}

impl ScopeRequest {
    pub(crate) fn decode(value: &Value) -> Result<Self, HostError> {
        decode(value, false, false)
    }

    fn key(&self) -> Result<ScopeKey, HostError> {
        scope_key(
            &self.workspace_id,
            &self.workspace_epoch,
            self.expected_revision,
        )
    }
}

impl GrantRequest {
    pub(crate) fn decode(value: &Value) -> Result<Self, HostError> {
        decode(value, true, false)
    }

    fn key(&self) -> Result<ScopeKey, HostError> {
        scope_key(
            &self.workspace_id,
            &self.workspace_epoch,
            self.expected_revision,
        )
    }

    fn id(&self) -> Result<u64, HostError> {
        positive_decimal(&self.grant_id).ok_or(HostError::Refused)
    }
}

impl PathRequest {
    pub(crate) fn decode(value: &Value) -> Result<Self, HostError> {
        decode(value, true, true)
    }

    fn key(&self) -> Result<ScopeKey, HostError> {
        scope_key(
            &self.workspace_id,
            &self.workspace_epoch,
            self.expected_revision,
        )
    }

    fn id(&self) -> Result<u64, HostError> {
        positive_decimal(&self.grant_id).ok_or(HostError::Refused)
    }
}

// Only the actual native host's CatalogActor snapshot is trusted. Do not
// deserialize a renderer snapshot and call this as an authorization check.
fn checked_scope(
    snapshot: &HostSnapshot,
    requested: ScopeKey,
) -> Result<CurrentWorkspace, HostError> {
    let workspace = requested.workspace_id.to_string();
    let epoch = requested.workspace_epoch.to_string();
    if snapshot.schema != 1
        || snapshot.revision != requested.expected_revision
        || snapshot.selected_workspace_id.as_deref() != Some(workspace.as_str())
    {
        return Err(HostError::ScopeChanged);
    }
    let mut matching = snapshot.workspaces.iter().filter(|row| row.id == workspace);
    let row = matching.next().ok_or(HostError::ScopeChanged)?;
    if matching.next().is_some() || row.workspace_epoch != epoch {
        return Err(HostError::ScopeChanged);
    }
    Ok(CurrentWorkspace {
        workspace_id: requested.workspace_id,
        workspace_epoch: requested.workspace_epoch,
        revision: requested.expected_revision,
    })
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GrantScope {
    grant_id: String,
    workspace_id: String,
    workspace_epoch: String,
    revision: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GrantDescriptor {
    #[serde(flatten)]
    scope: GrantScope,
    display_name: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub(crate) enum ChooseReceipt {
    Denied,
    Granted {
        #[serde(flatten)]
        grant: GrantDescriptor,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub(crate) enum RevokeReceipt {
    Revoked {
        #[serde(flatten)]
        scope: GrantScope,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum EntryType {
    Directory,
    File,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct EntryWire {
    name: String,
    kind: EntryType,
    bytes: Option<u64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ListReceipt {
    #[serde(flatten)]
    scope: GrantScope,
    entries: Vec<EntryWire>,
    excluded: usize,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct TextReceipt {
    #[serde(flatten)]
    scope: GrantScope,
    bytes: usize,
    text: String,
}

struct ActiveGrant {
    id: u64,
    workspace_id: u64,
    workspace_epoch: u64,
    display_name: String,
    #[cfg(not(all(target_os = "linux", feature = "native-project-worker-product")))]
    handle: ProjectGrant,
    #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
    custody: ProjectGrantCustody,
    // The actual affirmative native approval/activation revision, never
    // inferred from today's catalog state or a historical tool record.
    #[cfg(all(
        feature = "native-project-live-grant-observation",
        target_os = "linux",
        not(feature = "native-project-worker-product")
    ))]
    acquired_revision: Option<u64>,
}

impl ActiveGrant {
    fn matches_scope(&self, scope: CurrentWorkspace) -> bool {
        self.workspace_id == scope.workspace_id && self.workspace_epoch == scope.workspace_epoch
    }

    fn scope(&self, current: CurrentWorkspace) -> GrantScope {
        GrantScope {
            grant_id: self.id.to_string(),
            workspace_id: self.workspace_id.to_string(),
            workspace_epoch: self.workspace_epoch.to_string(),
            revision: current.revision,
        }
    }

    fn descriptor(&self, current: CurrentWorkspace) -> GrantDescriptor {
        GrantDescriptor {
            scope: self.scope(current),
            display_name: self.display_name.clone(),
        }
    }

    #[cfg(not(all(target_os = "linux", feature = "native-project-worker-product")))]
    fn access(&self, current: CurrentWorkspace) -> AccessRequest {
        AccessRequest {
            grant_id: self.id,
            workspace_id: self.workspace_id,
            workspace_epoch: self.workspace_epoch,
            expected_revision: current.revision,
        }
    }
}

struct Session {
    // One active volatile grant, replaced only by a fresh native approval.
    // Switching scope blocks access; an approved new grant replaces old
    // ownership. No hidden regrant/import on restart.
    active: Option<ActiveGrant>,
    next_id: Option<u64>,
}

/// Volatile host-local authority, not another catalog writer. The model/team
/// host must retain and shut down this owner before releasing its sole actual
/// profile lease. No operations queued behind an active native picker or file
/// read. A future host adapter must use a bounded worker, not the UI thread.
pub(crate) struct ProjectHost {
    session: Mutex<Session>,
    closing: AtomicBool,
}

/// Inactive native-only observation. Holding this guard prevents a revoke
/// or replacement of the single actual session grant while comparison is
/// in progress. It is deliberately move-only, !Send (MutexGuard), carries
/// no path/handle, and cannot perform an operation or mint a tool permit.
#[cfg(all(
    feature = "native-project-live-grant-observation",
    target_os = "linux",
    not(feature = "native-project-worker-product")
))]
#[allow(dead_code)] // Future native tool admission; no command/worker wiring.
pub(crate) struct VerifiedLiveProjectGrant<'a> {
    host: &'a ProjectHost,
    session: MutexGuard<'a, Session>,
    scope: CurrentWorkspace,
    grant_id: u64,
    acquired_revision: u64,
    scope_sha256: [u8; 32],
}

#[cfg(all(
    feature = "native-project-live-grant-observation",
    target_os = "linux",
    not(feature = "native-project-worker-product")
))]
#[allow(dead_code)] // Inactive evidence boundary, never an IPC DTO.
impl VerifiedLiveProjectGrant<'_> {
    pub(crate) fn current_scope(&self) -> CurrentWorkspace {
        self.scope
    }

    pub(crate) fn grant_id(&self) -> u64 {
        self.grant_id
    }

    pub(crate) fn acquired_revision(&self) -> u64 {
        self.acquired_revision
    }

    pub(crate) fn scope_sha256(&self) -> [u8; 32] {
        self.scope_sha256
    }

    /// Historical tag23 values may only be compared AFTER observing the
    /// independently acquired live grant. The candidate digest contract
    /// still needs explicit durable mapping. Even a match is merely a
    /// comparison, not a durable admission or permission to read/send.
    /// Consume this short-lived observation and recheck the real actor
    /// revision and protected held descriptor before releasing the guard.
    pub(crate) fn compare_historical(
        self,
        historical_grant_id: u64,
        historical_acquisition_revision: u64,
        historical_scope_sha256: [u8; 32],
        mut snapshot: impl FnMut() -> Result<HostSnapshot, HostError>,
    ) -> Result<(), HostError> {
        let key = ScopeKey {
            workspace_id: self.scope.workspace_id,
            workspace_epoch: self.scope.workspace_epoch,
            expected_revision: self.scope.revision,
        };
        let selected = self.host.current_scope(key, &mut snapshot)?;
        let active = ProjectHost::active(&self.session, self.grant_id, selected)?;
        let observed = active
            .handle
            .observe_live_protected_scope(selected, active.access(selected))?;
        if active.acquired_revision != Some(self.acquired_revision)
            || observed.acquired_revision() != self.acquired_revision
            || observed.grant_id() != self.grant_id
            || observed.current_scope() != self.scope
            || observed.scope_sha256() != self.scope_sha256
        {
            return Err(HostError::ScopeChanged);
        }
        self.host.current_scope(key, &mut snapshot)?;
        self.host.ensure_open()?;
        if historical_grant_id != self.grant_id
            || historical_acquisition_revision != self.acquired_revision
            || historical_scope_sha256 != self.scope_sha256
        {
            return Err(HostError::ScopeChanged);
        }
        Ok(())
    }
}

impl ProjectHost {
    /// Production must seed from native OS randomness (nonzero, enough
    /// remaining counter space); tests may use a fixed fixture seed. No
    /// renderer input or persisted grant ID survives a process restart.
    pub(crate) fn new(first_grant_id: u64) -> Result<Self, HostError> {
        if first_grant_id == 0 || first_grant_id == u64::MAX {
            return Err(HostError::Refused);
        }
        Ok(Self {
            session: Mutex::new(Session {
                active: None,
                next_id: Some(first_grant_id),
            }),
            closing: AtomicBool::new(false),
        })
    }

    fn ensure_open(&self) -> Result<(), HostError> {
        if self.closing.load(Ordering::Acquire) {
            Err(HostError::Unavailable)
        } else {
            Ok(())
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, Session>, HostError> {
        self.ensure_open()?;
        let session = self.session.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => HostError::Busy,
            TryLockError::Poisoned(_) => HostError::Unavailable,
        })?;
        self.ensure_open()?;
        Ok(session)
    }

    fn current_scope(
        &self,
        key: ScopeKey,
        snapshot: &mut impl FnMut() -> Result<HostSnapshot, HostError>,
    ) -> Result<CurrentWorkspace, HostError> {
        self.ensure_open()?;
        let actual = snapshot()?;
        self.ensure_open()?;
        checked_scope(&actual, key)
    }

    #[cfg(all(
        test,
        not(any(
            feature = "native-project-product",
            feature = "native-windows-project-product"
        ))
    ))]
    pub(crate) fn choose(
        &self,
        request: ScopeRequest,
        mut snapshot: impl FnMut() -> Result<HostSnapshot, HostError>,
        native_pick: impl FnOnce(CurrentWorkspace) -> Result<NativePickerResult, HostError>,
    ) -> Result<ChooseReceipt, HostError> {
        let key = request.key()?;
        let mut session = self.lock()?;
        let selected = self.current_scope(key, &mut snapshot)?;
        // No native dialog on an unsupported backend. This is still not a
        // production capability; Linux kernel support is verified by grant.
        if !cfg!(target_os = "linux") {
            return Err(HostError::UnsupportedPlatform);
        }
        let selection = native_pick(selected)?;
        let rechecked = self.current_scope(key, &mut snapshot)?;
        match selection {
            NativePickerResult::Denied => Ok(ChooseReceipt::Denied),
            NativePickerResult::Approved(approved) => {
                let id = session.next_id.ok_or(HostError::Unavailable)?;
                session.next_id = id.checked_add(1);
                // Never recycle even an attempted grant id.
                let handle = ProjectGrant::from_native_selection(id, rechecked, &approved.path)?;
                let display_name = approved
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or(HostError::Refused)?
                    .to_owned();
                // No root path crosses the renderer boundary. A stale OS
                // approval/open does not replace a previously approved grant.
                let current = self.current_scope(key, &mut snapshot)?;
                let active = ActiveGrant {
                    id,
                    workspace_id: current.workspace_id,
                    workspace_epoch: current.workspace_epoch,
                    display_name,
                    handle,
                    #[cfg(all(
                        feature = "native-project-live-grant-observation",
                        target_os = "linux"
                    ))]
                    acquired_revision: None,
                };
                let grant = active.descriptor(current);
                self.ensure_open()?;
                session.active = Some(active);
                Ok(ChooseReceipt::Granted { grant })
            }
        }
    }

    #[cfg(all(feature = "native-project-product", target_os = "linux"))]
    pub(crate) fn choose_protected(
        &self,
        request: ScopeRequest,
        mut snapshot: impl FnMut() -> Result<HostSnapshot, HostError>,
        policy: std::sync::Arc<pixh_project::ProtectedRootPolicy>,
        native_pick: impl FnOnce() -> Result<Option<PathBuf>, HostError>,
        native_approve: impl FnOnce(&std::path::Path, CurrentWorkspace) -> Result<bool, HostError>,
    ) -> Result<ChooseReceipt, HostError> {
        let key = request.key()?;
        let mut session = self.lock()?;
        self.current_scope(key, &mut snapshot)?;
        if !policy.available() {
            return Err(HostError::Unavailable);
        }
        let picked = native_pick()?;
        let current = self.current_scope(key, &mut snapshot)?;
        let Some(path) = picked else {
            return Ok(ChooseReceipt::Denied);
        };
        let id = session.next_id.ok_or(HostError::Unavailable)?;
        session.next_id = id.checked_add(1);
        // Capture the actual approved-candidate root handle BEFORE asking for
        // permission. No list/read/descriptor publication while unapproved.
        let handle = ProjectGrant::from_protected_native_candidate(id, current, &path, policy)?;
        let display_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(HostError::Refused)?
            .to_owned();
        let current = self.current_scope(key, &mut snapshot)?;
        if !native_approve(&path, current)? {
            self.current_scope(key, &mut snapshot)?;
            return Ok(ChooseReceipt::Denied);
        }
        self.current_scope(key, &mut snapshot)?;
        handle.revalidate_native_candidate()?;
        let current = self.current_scope(key, &mut snapshot)?;
        let active = ActiveGrant {
            id,
            workspace_id: current.workspace_id,
            workspace_epoch: current.workspace_epoch,
            display_name,
            #[cfg(not(feature = "native-project-worker-product"))]
            handle,
            #[cfg(feature = "native-project-worker-product")]
            custody: ProjectGrantCustody::from_approved_native_grant(
                handle,
                current,
                AccessRequest {
                    grant_id: id,
                    workspace_id: current.workspace_id,
                    workspace_epoch: current.workspace_epoch,
                    expected_revision: current.revision,
                },
            )?,
            #[cfg(all(
                feature = "native-project-live-grant-observation",
                target_os = "linux",
                not(feature = "native-project-worker-product")
            ))]
            acquired_revision: Some(current.revision),
        };
        let grant = active.descriptor(current);
        self.ensure_open()?;
        session.active = Some(active);
        Ok(ChooseReceipt::Granted { grant })
    }

    #[cfg(all(feature = "native-windows-project-product", target_os = "windows"))]
    pub(crate) fn choose_windows_owned(
        &self,
        request: ScopeRequest,
        mut snapshot: impl FnMut() -> Result<HostSnapshot, HostError>,
        area: &WindowsProjectsArea,
        native_pick: impl FnOnce(&std::path::Path) -> Result<Option<PathBuf>, HostError>,
        native_approve: impl FnOnce(&WindowsPendingGrant, CurrentWorkspace) -> Result<bool, HostError>,
    ) -> Result<ChooseReceipt, HostError> {
        let key = request.key()?;
        let mut session = self.lock()?;
        self.current_scope(key, &mut snapshot)?;
        let anchor = area.anchor()?;
        let path = anchor.picker_start_path()?;
        let picked = native_pick(&path)?;
        let current = self.current_scope(key, &mut snapshot)?;
        let Some(path) = picked else {
            return Ok(ChooseReceipt::Denied);
        };
        let id = session.next_id.ok_or(HostError::Unavailable)?;
        session.next_id = id.checked_add(1);
        let pending = anchor.capture_native_selection(id, current, &path)?;
        let display_name = pending
            .display_path()
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(HostError::Refused)?
            .to_owned();
        let current = self.current_scope(key, &mut snapshot)?;
        pending.revalidate_for_native_consent(current)?;
        if !native_approve(&pending, current)? {
            self.current_scope(key, &mut snapshot)?;
            return Ok(ChooseReceipt::Denied);
        }
        let current = self.current_scope(key, &mut snapshot)?;
        let handle = pending.finish_after_native_approval(current)?;
        let current = self.current_scope(key, &mut snapshot)?;
        let active = ActiveGrant {
            id,
            workspace_id: current.workspace_id,
            workspace_epoch: current.workspace_epoch,
            display_name,
            handle,
        };
        let grant = active.descriptor(current);
        self.ensure_open()?;
        session.active = Some(active);
        Ok(ChooseReceipt::Granted { grant })
    }

    #[cfg(any(
        all(feature = "native-project-product", target_os = "linux"),
        all(feature = "native-windows-project-product", target_os = "windows")
    ))]
    pub(crate) fn is_open(&self) -> bool {
        self.ensure_open().is_ok()
    }

    /// Observe the *actual* currently selected active grant from the same
    /// native owner. No historical grant id/digest or renderer snapshot is
    /// accepted here. No path access, list/read, tool approval, provider
    /// request, actor mutation or future v7 activation.
    #[cfg(all(
        feature = "native-project-live-grant-observation",
        target_os = "linux",
        not(feature = "native-project-worker-product")
    ))]
    #[allow(dead_code)] // Future native admission will consume the observation.
    pub(crate) fn verify_current_live_grant(
        &self,
        expected: CurrentWorkspace,
        mut snapshot: impl FnMut() -> Result<HostSnapshot, HostError>,
    ) -> Result<VerifiedLiveProjectGrant<'_>, HostError> {
        if expected.workspace_id == 0
            || expected.workspace_epoch == 0
            || !(1..=MAX_REVISION).contains(&expected.revision)
        {
            return Err(HostError::Refused);
        }
        let key = ScopeKey {
            workspace_id: expected.workspace_id,
            workspace_epoch: expected.workspace_epoch,
            expected_revision: expected.revision,
        };
        let session = self.lock()?;
        let selected = self.current_scope(key, &mut snapshot)?;
        let active = session
            .active
            .as_ref()
            .filter(|active| active.matches_scope(selected))
            .ok_or(HostError::Refused)?;
        let acquired_revision = active.acquired_revision.ok_or(HostError::Refused)?;
        let observed = active
            .handle
            .observe_live_protected_scope(selected, active.access(selected))?;
        if observed.current_scope() != selected
            || observed.grant_id() != active.id
            || observed.acquired_revision() != acquired_revision
        {
            return Err(HostError::ScopeChanged);
        }
        let grant_id = observed.grant_id();
        let scope_sha256 = observed.scope_sha256();
        self.current_scope(key, &mut snapshot)?;
        self.ensure_open()?;
        Ok(VerifiedLiveProjectGrant {
            host: self,
            session,
            scope: selected,
            grant_id,
            acquired_revision,
            scope_sha256,
        })
    }

    /// Transfer one exclusive operation lease from the currently approved
    /// active grant. No mutex or UI guard travels with the worker.
    #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
    pub(crate) fn begin_product_operation(
        &self,
        expected: CurrentWorkspace,
        mut snapshot: impl FnMut() -> Result<HostSnapshot, HostError>,
    ) -> Result<ProjectGrantUse, HostError> {
        let key = ScopeKey {
            workspace_id: expected.workspace_id,
            workspace_epoch: expected.workspace_epoch,
            expected_revision: expected.revision,
        };
        let session = self.lock()?;
        let selected = self.current_scope(key, &mut snapshot)?;
        let active = session
            .active
            .as_ref()
            .filter(|active| active.matches_scope(selected))
            .ok_or(HostError::Refused)?;
        let lease = active
            .custody
            .begin_operation()
            .map_err(|_| HostError::Busy)?;
        lease.grant_and_access(selected)?;
        self.current_scope(key, &mut snapshot)?;
        self.ensure_open()?;
        Ok(lease)
    }

    pub(crate) fn current(
        &self,
        request: ScopeRequest,
        mut snapshot: impl FnMut() -> Result<HostSnapshot, HostError>,
    ) -> Result<Option<GrantDescriptor>, HostError> {
        let key = request.key()?;
        let session = self.lock()?;
        let selected = self.current_scope(key, &mut snapshot)?;
        let active = session
            .active
            .as_ref()
            .filter(|active| active.matches_scope(selected));
        #[cfg(all(feature = "native-windows-project-product", target_os = "windows"))]
        if let Some(active) = active {
            active
                .handle
                .revalidate_native_candidate(selected, active.access(selected))?;
        }
        let grant = active.map(|active| active.descriptor(selected));
        self.current_scope(key, &mut snapshot)?;
        Ok(grant)
    }

    fn active(
        session: &Session,
        id: u64,
        selected: CurrentWorkspace,
    ) -> Result<&ActiveGrant, HostError> {
        session
            .active
            .as_ref()
            .filter(|active| active.id == id && active.matches_scope(selected))
            .ok_or(HostError::Refused)
    }

    pub(crate) fn list(
        &self,
        request: PathRequest,
        mut snapshot: impl FnMut() -> Result<HostSnapshot, HostError>,
    ) -> Result<ListReceipt, HostError> {
        let key = request.key()?;
        let id = request.id()?;
        let session = self.lock()?;
        let selected = self.current_scope(key, &mut snapshot)?;
        let active = Self::active(&session, id, selected)?;
        #[cfg(not(all(target_os = "linux", feature = "native-project-worker-product")))]
        let DirectoryListing { entries, excluded } =
            active
                .handle
                .list(selected, active.access(selected), &request.components)?;
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        let DirectoryListing { entries, excluded } = {
            let lease = active
                .custody
                .begin_operation()
                .map_err(|_| HostError::Busy)?;
            let (grant, access) = lease.grant_and_access(selected)?;
            let result = grant.list(selected, access, &request.components)?;
            lease.require_live()?;
            result
        };
        let current = self.current_scope(key, &mut snapshot)?;
        if entries
            .iter()
            .any(|entry| entry.bytes.is_some_and(|bytes| bytes > MAX_REVISION))
        {
            return Err(HostError::TooLarge);
        }
        let scope = active.scope(current);
        Ok(ListReceipt {
            scope,
            entries: entries
                .into_iter()
                .map(|entry| EntryWire {
                    name: entry.name,
                    kind: match entry.kind {
                        EntryKind::Directory => EntryType::Directory,
                        EntryKind::File => EntryType::File,
                    },
                    bytes: entry.bytes,
                })
                .collect(),
            excluded,
        })
    }

    pub(crate) fn read(
        &self,
        request: PathRequest,
        mut snapshot: impl FnMut() -> Result<HostSnapshot, HostError>,
    ) -> Result<TextReceipt, HostError> {
        let key = request.key()?;
        let id = request.id()?;
        let session = self.lock()?;
        let selected = self.current_scope(key, &mut snapshot)?;
        let active = Self::active(&session, id, selected)?;
        #[cfg(not(all(target_os = "linux", feature = "native-project-worker-product")))]
        let TextFile { bytes, text } =
            active
                .handle
                .read_text(selected, active.access(selected), &request.components)?;
        #[cfg(all(target_os = "linux", feature = "native-project-worker-product"))]
        let TextFile { bytes, text } = {
            let lease = active
                .custody
                .begin_operation()
                .map_err(|_| HostError::Busy)?;
            let (grant, access) = lease.grant_and_access(selected)?;
            let result = grant.read_text(selected, access, &request.components)?;
            lease.require_live()?;
            result
        };
        // Discard actual bytes if the selected scope/revision changed during
        // filesystem IO. No stale or cross-workspace text response.
        let current = self.current_scope(key, &mut snapshot)?;
        Ok(TextReceipt {
            scope: active.scope(current),
            bytes,
            text,
        })
    }

    pub(crate) fn revoke(
        &self,
        request: GrantRequest,
        mut snapshot: impl FnMut() -> Result<HostSnapshot, HostError>,
    ) -> Result<RevokeReceipt, HostError> {
        let key = request.key()?;
        let id = request.id()?;
        let mut session = self.lock()?;
        let selected = self.current_scope(key, &mut snapshot)?;
        let scope = Self::active(&session, id, selected)?.scope(selected);
        self.current_scope(key, &mut snapshot)?;
        // Drop the real owned handle. If subsequent readback is unavailable,
        // no fake receipt: current() can later reconcile, no automatic grant.
        drop(session.active.take());
        self.current_scope(key, &mut snapshot)?;
        Ok(RevokeReceipt::Revoked { scope })
    }

    /// Called only by native owner on shutdown, off the UI thread, before
    /// dropping the catalog owner/lease. Direct IO is joined by the session
    /// lock. The worker custody variant revokes independently; the existing
    /// outer native owner must then join the actual model worker before
    /// releasing its sole catalog lease. Revocation alone is not a join.
    pub(crate) fn shutdown(&self) -> Result<(), HostError> {
        self.closing.store(true, Ordering::Release);
        let mut session = self.session.lock().map_err(|_| HostError::Unavailable)?;
        drop(session.active.take());
        session.next_id = None;
        Ok(())
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    feature = "native-project-live-grant-observation",
    not(feature = "native-project-worker-product")
))]
mod live_grant_tests {
    use super::*;
    use pixh_core::{WorkspaceEpoch, WorkspaceId};
    use pixh_host::HostProfile;
    use pixh_store::{CatalogActor, HostCapabilities};
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "pixh-live-grant-host-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn actor(&self) -> CatalogActor {
            let actor = CatalogActor::open(
                HostProfile::open(&self.0.join("app")).unwrap(),
                HostCapabilities {
                    runtime: false,
                    teams: true,
                },
            )
            .unwrap();
            let workspace = WorkspaceId::new(1).unwrap();
            actor
                .create_workspace(0, workspace, WorkspaceEpoch::new(7).unwrap(), "fixture", 6)
                .unwrap();
            actor.select_workspace(1, Some(workspace)).unwrap();
            actor
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn snapshot(actor: &CatalogActor) -> Result<HostSnapshot, HostError> {
        actor.snapshot().map_err(|_| HostError::Unavailable)
    }

    #[test]
    fn live_grant_never_mints_from_legacy_metadata_or_unprotected_handle() {
        let scratch = Scratch::new();
        let actor = scratch.actor();
        let selected = CurrentWorkspace {
            workspace_id: 1,
            workspace_epoch: 7,
            revision: 2,
        };
        let host = ProjectHost::new(9).unwrap();
        assert!(matches!(
            host.verify_current_live_grant(selected, || snapshot(&actor)),
            Err(HostError::Refused)
        ));
        let project = scratch.0.join("project");
        fs::create_dir(&project).unwrap();
        let handle = ProjectGrant::from_native_selection(9, selected, &project).unwrap();
        // Test-only negative fixture. No protected policy, native approval,
        // or live proof is forged; this can never become a valid observation.
        host.session.lock().unwrap().active = Some(ActiveGrant {
            id: 9,
            workspace_id: 1,
            workspace_epoch: 7,
            display_name: "fixture".into(),
            handle,
            acquired_revision: None,
        });
        assert!(matches!(
            host.verify_current_live_grant(selected, || snapshot(&actor)),
            Err(HostError::Refused)
        ));
        // Even incorrectly populated historical metadata cannot make an
        // unprotected descriptor a protected live root.
        host.session
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .acquired_revision = Some(2);
        assert!(matches!(
            host.verify_current_live_grant(selected, || snapshot(&actor)),
            Err(HostError::UnsafePath)
        ));

        // Only actual actor state supplies the current scope. After a real
        // committed workspace transition, stale requests and a stale
        // internal observation are both refused before protected IO.
        let before = actor.snapshot().unwrap();
        actor.select_workspace(before.revision, None).unwrap();
        assert!(matches!(
            host.verify_current_live_grant(selected, || snapshot(&actor)),
            Err(HostError::ScopeChanged)
        ));
        let invalid_old_observation = VerifiedLiveProjectGrant {
            host: &host,
            session: host.session.lock().unwrap(),
            scope: selected,
            grant_id: 9,
            acquired_revision: 2,
            scope_sha256: [42; 32],
        };
        assert_eq!(
            invalid_old_observation.compare_historical(9, 2, [42; 32], || snapshot(&actor)),
            Err(HostError::ScopeChanged)
        );
        host.shutdown().unwrap();
        assert!(matches!(
            host.verify_current_live_grant(selected, || panic!("closed host must not read actor")),
            Err(HostError::Unavailable)
        ));
        actor.shutdown().unwrap();
    }
}
