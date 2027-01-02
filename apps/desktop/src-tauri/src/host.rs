//! Original desktop adapter: only the unified CatalogActor has durable
//! authority. No model, process, old journal or fallback service is opened.
use pixh_core::{RunId, RunKey, WorkspaceEpoch, WorkspaceId};
use pixh_host::HostProfile;
use pixh_store::{CatalogActor, HostCapabilities, HostSnapshot};
#[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
use pixh_store::{
    Disposition, MAX_TRANSCRIPT_PAGE, MAX_TRANSCRIPT_TEXT_BYTES, TranscriptPage, TranscriptRead,
    TranscriptScope,
};
#[cfg(feature = "native-model-runtime")]
use pixh_store::{TranscriptWindow, TranscriptWindowRead};
#[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
use serde::Serialize;
use std::{fs, io, path::Path, sync::Arc};

pub(crate) const MAX_REVISION: u64 = 9_007_199_254_740_991;
const DEFAULT_TITLE: &str = "本地工作区";

#[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppendMessageReceipt {
    workspace_id: String,
    workspace_epoch: String,
    message_id: String,
    revision: u64,
}

#[derive(Clone)]
pub(crate) struct NativeHost {
    #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
    pub(crate) lsp: crate::native_lsp::NativeLsp,
    #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
    pub(crate) plugins: crate::native_plugins::NativePlugins,
    #[cfg(all(not(feature = "native-smoke"), not(feature = "native-model-runtime")))]
    catalog: Arc<CatalogActor>,
    #[cfg(feature = "native-model-runtime")]
    pub(crate) model: Arc<crate::model_host::ModelHost>,
    #[cfg(feature = "native-smoke")]
    catalog: Arc<std::sync::Mutex<Option<CatalogActor>>>,
}

pub(crate) fn id(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 20 || text.starts_with('0') {
        return None;
    }
    let number = text.parse::<u64>().ok()?;
    (number > 0 && number.to_string() == text).then_some(number)
}

pub(crate) fn scope(
    workspace: &str,
    epoch: &str,
    revision: u64,
) -> Result<(WorkspaceId, WorkspaceEpoch), &'static str> {
    if revision > MAX_REVISION {
        return Err("native request refused");
    }
    let workspace = id(workspace)
        .and_then(WorkspaceId::new)
        .ok_or("native request refused")?;
    let epoch = id(epoch)
        .and_then(WorkspaceEpoch::new)
        .ok_or("native request refused")?;
    Ok((workspace, epoch))
}

// Both callers validate canonical positive decimal IDs with scope() first.
// Exact string equality is then equivalent to validating and parsing every
// snapshot row, including rejection of any noncanonical row.
fn snapshot_has_scope(snapshot: &HostSnapshot, workspace: &str, epoch: &str) -> bool {
    snapshot
        .workspaces
        .iter()
        .any(|w| w.id == workspace && w.workspace_epoch == epoch)
}

impl NativeHost {
    pub(crate) fn open(app_root: &Path) -> Result<Self, io::Error> {
        // The only caller-supplied directory is the trusted OS resolver
        // (or an explicitly isolated native test profile). The renderer
        // never controls it. pixh-host owns the leaf and exclusive lock.
        let parent = app_root
            .parent()
            .ok_or_else(|| io::Error::other("application data root unavailable"))?;
        fs::create_dir_all(parent)
            .map_err(|_| io::Error::other("application data parent unavailable"))?;
        let profile = HostProfile::open(app_root).map_err(|e| io::Error::other(e.to_string()))?;
        #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
        let plugins = crate::native_plugins::NativePlugins::new(profile.root());
        #[cfg(feature = "native-model-runtime")]
        let purge_path = profile.root().join("purge.json");
        let ordinary = HostCapabilities {
            runtime: false,
            teams: true,
        };
        #[cfg(feature = "native-anthropic-model-runtime")]
        let catalog = match CatalogActor::prepare_native_protocol_startup(profile)
            .map_err(|_| io::Error::other("verified local protocol storage startup refused"))?
        {
            pixh_store::NativeProtocolStartup::Ordinary(profile) => {
                CatalogActor::open(profile, ordinary)
                    .map_err(|e| io::Error::other(e.to_string()))?
            }
            pixh_store::NativeProtocolStartup::Protocol(actor) => *actor,
        };
        #[cfg(all(
            not(feature = "native-anthropic-model-runtime"),
            target_os = "linux",
            feature = "native-compatible-v7-startup"
        ))]
        let catalog = crate::native_consent::open_startup_catalog(profile, ordinary)?;
        #[cfg(all(
            not(feature = "native-anthropic-model-runtime"),
            not(all(target_os = "linux", feature = "native-compatible-v7-startup"))
        ))]
        let catalog =
            CatalogActor::open(profile, ordinary).map_err(|e| io::Error::other(e.to_string()))?;
        let snapshot = catalog
            .snapshot()
            .map_err(|e| io::Error::other(e.to_string()))?;
        #[cfg(feature = "native-anthropic-model-runtime")]
        let protocol_storage = {
            let state = catalog
                .protocol_model_setup_state()
                .map_err(|_| io::Error::other("verified local protocol storage unavailable"))?;
            if state.revision != snapshot.revision || state.runtime_enabled {
                return Err(io::Error::other("invalid protocol startup state"));
            }
            state.storage == pixh_store::ProtocolModelStorage::ProtocolV8
        };
        // Only a pristine catalog receives one real default workspace. Do
        // not use an absent selection as a signal to alter existing state.
        let pristine = snapshot.revision == 0
            && snapshot.workspaces.is_empty()
            && snapshot.runs.is_empty()
            && snapshot.selected_workspace_id.is_none();
        #[cfg(feature = "native-anthropic-model-runtime")]
        let pristine = pristine && !protocol_storage;
        if pristine {
            let id = WorkspaceId::new(1).expect("fixed default workspace");
            let epoch = WorkspaceEpoch::new(1).expect("fixed default epoch");
            let revision = catalog
                .create_workspace(0, id, epoch, DEFAULT_TITLE, 6)
                .map_err(|e| io::Error::other(e.to_string()))?;
            catalog
                .select_workspace(revision, Some(id))
                .map_err(|e| io::Error::other(e.to_string()))?;
        }
        #[cfg(feature = "native-model-runtime")]
        let model = Arc::new(crate::model_host::ModelHost::new(
            Arc::new(catalog),
            purge_path,
        ));
        #[cfg(feature = "native-anthropic-model-runtime")]
        if protocol_storage {
            model.mark_protocol_storage();
        }
        Ok(Self {
            #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
            lsp: crate::native_lsp::NativeLsp::new(),
            #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
            plugins,
            #[cfg(all(not(feature = "native-smoke"), not(feature = "native-model-runtime")))]
            catalog: Arc::new(catalog),
            #[cfg(feature = "native-model-runtime")]
            model,
            #[cfg(feature = "native-smoke")]
            catalog: Arc::new(std::sync::Mutex::new(Some(catalog))),
        })
    }

    // The ordinary desktop path retains its direct Arc and no extra lock.
    // Private smoke custody can be explicitly revoked once the native loop
    // exits, even if Tauri still retains a clone of managed state. A held
    // operation finishes while holding the same mutex before shutdown; a
    // later operation sees None and cannot touch a reopened profile.
    fn with_catalog<T>(
        &self,
        action: impl FnOnce(&CatalogActor) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        #[cfg(all(not(feature = "native-smoke"), not(feature = "native-model-runtime")))]
        {
            action(&self.catalog)
        }
        #[cfg(feature = "native-model-runtime")]
        {
            self.model.with_catalog(action)
        }
        #[cfg(feature = "native-smoke")]
        {
            let owned = self
                .catalog
                .lock()
                .map_err(|_| "native catalog unavailable")?;
            let catalog = owned.as_ref().ok_or("native catalog unavailable")?;
            action(catalog)
        }
    }

    pub(crate) fn snapshot(&self) -> Result<HostSnapshot, &'static str> {
        self.with_catalog(|catalog| catalog.snapshot().map_err(|_| "native catalog unavailable"))
    }

    /// Extend the canonical serialized store view with one native-only
    /// capability. The actor remains authoritative for every journal field;
    /// no renderer object is accepted and no other field can be altered.
    pub(crate) fn snapshot_wire(&self) -> Result<serde_json::Value, &'static str> {
        let snapshot = self.snapshot()?;
        #[cfg(feature = "native-team-product")]
        let team_enabled = self.model.team_capability_at(snapshot.revision)?;
        #[cfg(feature = "native-team-wave-product")]
        let wave_supported = self.model.wave_supported_at(snapshot.revision)?;
        #[cfg(feature = "native-team-wave-product")]
        let wave_blocked = if wave_supported {
            self.model.wave_mutation_blocked_at(snapshot.revision)?
        } else {
            false
        };
        #[cfg(all(target_os = "linux", feature = "native-compatible-v7-startup"))]
        let startup_mode = self.with_catalog(|actor| {
            actor
                .native_v7_startup_mode(snapshot.revision)
                .map_err(|_| "native snapshot unavailable")
        })?;
        #[cfg(all(target_os = "linux", feature = "native-compatible-v7-project-startup"))]
        let project_task_policy =
            if startup_mode == Some(pixh_store::CompatibleV7OpenKind::ProjectInitial) {
                Some(self.model.project_task_policy_at(snapshot.revision)?)
            } else {
                None
            };
        let mut value =
            serde_json::to_value(snapshot).map_err(|_| "native snapshot unavailable")?;
        let capabilities = value
            .get_mut("capabilities")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("native snapshot unavailable")?;
        #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
        if self.lsp.ready()
            && capabilities
                .insert("nativeLsp".to_owned(), true.into())
                .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
        if self.plugins.ready()
            && capabilities
                .insert("pluginManagement".to_owned(), true.into())
                .is_some()
        {
            return Err("native snapshot capability collision");
        }
        if capabilities
            .insert("workspaces".to_owned(), serde_json::Value::Bool(true))
            .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
        if capabilities
            .insert("transcript".to_owned(), serde_json::Value::Bool(true))
            .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(feature = "native-model-runtime")]
        if capabilities
            .insert("transcriptWindow".to_owned(), serde_json::Value::Bool(true))
            .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(feature = "native-model-runtime")]
        let legacy_model = self.model.legacy_model_available();
        #[cfg(feature = "native-anthropic-model-runtime")]
        {
            if capabilities
                .insert("protocolModelSetup".to_owned(), true.into())
                .is_some()
            {
                return Err("native snapshot capability collision");
            }
            // Existing runtime wire bit denotes the legacy OpenAI IPC path.
            // Actual v8 session permission is separately read from its own
            // native setup command; never expose the old send path as ready.
            if !legacy_model {
                capabilities.insert("runtime".to_owned(), false.into());
            }
        }
        // Never expose the legacy provider UI or legacy model recovery
        // controls for a selected v8 journal. The protocol controls require
        // their own actual native IPC and separate renderer integration.
        #[cfg(feature = "native-model-runtime")]
        if legacy_model
            && capabilities
                .insert("piSession".to_owned(), true.into())
                .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(feature = "native-model-runtime")]
        if legacy_model
            && capabilities
                .insert("modelListing".to_owned(), true.into())
                .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(feature = "native-model-runtime")]
        if legacy_model
            && capabilities
                .insert("modelSetup".to_owned(), serde_json::Value::Bool(true))
                .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(feature = "native-model-runtime")]
        if legacy_model
            && capabilities
                .insert(
                    "modelLocalTransport".to_owned(),
                    serde_json::Value::Bool(true),
                )
                .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(feature = "native-model-runtime")]
        if legacy_model
            && capabilities
                .insert("modelRecovery".to_owned(), serde_json::Value::Bool(true))
                .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(feature = "native-model-runtime")]
        if legacy_model
            && capabilities
                .insert("modelDisconnect".to_owned(), serde_json::Value::Bool(true))
                .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(feature = "native-model-runtime")]
        if legacy_model
            && capabilities
                .insert(
                    "modelProfileLifecycle".to_owned(),
                    serde_json::Value::Bool(true),
                )
                .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(feature = "native-model-discovery")]
        if capabilities
            .insert("modelDiscovery".to_owned(), serde_json::Value::Bool(true))
            .is_some()
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(feature = "native-team-product")]
        {
            if capabilities
                .insert("teamSetup".to_owned(), serde_json::Value::Bool(true))
                .is_some()
            {
                return Err("native snapshot capability collision");
            }
            if team_enabled {
                for key in ["teamCatalog", "teamManualLifecycle"] {
                    if capabilities
                        .insert(key.to_owned(), serde_json::Value::Bool(true))
                        .is_some()
                    {
                        return Err("native snapshot capability collision");
                    }
                }
            }
        }
        #[cfg(feature = "native-team-execution-product")]
        for key in ["teamExecutionSetup", "teamExecutionActions"] {
            if capabilities
                .insert(key.to_owned(), serde_json::Value::Bool(true))
                .is_some()
            {
                return Err("native snapshot capability collision");
            }
        }
        #[cfg(feature = "native-team-wave-product")]
        if wave_supported
            && (capabilities
                .insert(
                    "teamWaveMutationBlocked".to_owned(),
                    serde_json::Value::Bool(wave_blocked),
                )
                .is_some()
                || capabilities
                    .insert(
                        "teamExecutionWave".to_owned(),
                        serde_json::Value::Bool(true),
                    )
                    .is_some())
        {
            return Err("native snapshot capability collision");
        }
        #[cfg(all(target_os = "linux", feature = "native-compatible-v7-startup"))]
        {
            let key = match startup_mode {
                Some(pixh_store::CompatibleV7OpenKind::Team) => Some("storageCompatibleV7Team"),
                #[cfg(feature = "native-compatible-v7-project-startup")]
                Some(pixh_store::CompatibleV7OpenKind::ProjectInitial) => {
                    Some("storageCompatibleV7ProjectInitial")
                }
                _ => None,
            };
            if let Some(key) = key
                && capabilities
                    .insert(key.to_owned(), serde_json::Value::Bool(true))
                    .is_some()
            {
                return Err("native snapshot capability collision");
            }
        }
        #[cfg(all(target_os = "linux", feature = "native-compatible-v7-project-startup"))]
        if let Some((setup_allowed, run_idle, blocked)) = project_task_policy {
            for (key, flag) in [
                ("projectTaskExecution", true),
                ("projectTaskSetupAllowed", setup_allowed),
                ("projectTaskRunIdle", run_idle),
                ("projectTaskMutationBlocked", blocked),
                ("projectTaskReactivationAllowed", run_idle && !setup_allowed),
            ] {
                if capabilities
                    .insert(key.to_owned(), serde_json::Value::Bool(flag))
                    .is_some()
                {
                    return Err("native snapshot capability collision");
                }
            }
        }
        Ok(value)
    }

    #[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
    fn selected_transcript_scope(
        &self,
        workspace: &str,
        epoch: &str,
        revision: u64,
    ) -> Result<TranscriptScope, &'static str> {
        let (workspace_id, workspace_epoch) = scope(workspace, epoch, revision)?;
        let snapshot = self.snapshot()?;
        if snapshot.revision != revision
            || snapshot.selected_workspace_id.as_deref() != Some(workspace)
            || !snapshot_has_scope(&snapshot, workspace, epoch)
        {
            return Err("native transcript scope or revision refused");
        }
        Ok(TranscriptScope {
            workspace: workspace_id,
            epoch: workspace_epoch,
        })
    }

    #[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
    pub(crate) fn read_transcript(
        &self,
        workspace: &str,
        epoch: &str,
        revision: u64,
        after_revision: u64,
        limit: usize,
    ) -> Result<TranscriptPage, &'static str> {
        if after_revision > revision || !(1..=MAX_TRANSCRIPT_PAGE).contains(&limit) {
            return Err("native transcript cursor refused");
        }
        let scope = self.selected_transcript_scope(workspace, epoch, revision)?;
        self.with_catalog(|catalog| {
            catalog
                .read_transcript(TranscriptRead {
                    scope,
                    expected_revision: revision,
                    after_revision,
                    limit,
                })
                .map_err(|_| "native transcript unavailable; refresh state")
        })
    }

    #[cfg(feature = "native-model-runtime")]
    pub(crate) fn read_transcript_window(
        &self,
        workspace: &str,
        epoch: &str,
        revision: u64,
        before_revision: Option<u64>,
        limit: usize,
    ) -> Result<TranscriptWindow, &'static str> {
        if before_revision.is_some_and(|cursor| cursor == 0 || cursor > revision)
            || !(1..=MAX_TRANSCRIPT_PAGE).contains(&limit)
        {
            return Err("native transcript cursor refused");
        }
        let scope = self.selected_transcript_scope(workspace, epoch, revision)?;
        self.with_catalog(|catalog| {
            catalog
                .read_transcript_window(TranscriptWindowRead {
                    scope,
                    expected_revision: revision,
                    before_revision,
                    limit,
                })
                .map_err(|_| "native transcript unavailable; refresh state")
        })
    }

    #[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
    pub(crate) fn append_user_message(
        &self,
        workspace: &str,
        epoch: &str,
        revision: u64,
        text: &str,
    ) -> Result<AppendMessageReceipt, &'static str> {
        #[cfg(feature = "native-model-runtime")]
        let body = self.model.body_storage()?;
        #[cfg(feature = "native-model-runtime")]
        let limit = if body {
            pixh_store::MAX_USER_BODY_BYTES
        } else {
            MAX_TRANSCRIPT_TEXT_BYTES
        };
        #[cfg(not(feature = "native-model-runtime"))]
        let limit = MAX_TRANSCRIPT_TEXT_BYTES;
        if text.len() > limit || text.trim().is_empty() || text.contains('\0') {
            return Err("native message text refused");
        }
        let scope = self.selected_transcript_scope(workspace, epoch, revision)?;
        let receipt = self.with_catalog(|catalog| {
            #[cfg(feature = "native-model-runtime")]
            if body {
                return catalog
                    .append_user_message_body_local(revision, scope, text)
                    .map_err(|_| "native message not confirmed; refresh state");
            }
            catalog
                .append_user_message_local(revision, scope, text)
                .map_err(|_| "native message not confirmed; refresh state")
        })?;
        if receipt.disposition != Disposition::Committed
            || receipt.intent.is_some()
            || revision.checked_add(1) != Some(receipt.revision)
            || receipt.revision > MAX_REVISION
        {
            return Err("native message outcome unknown; refresh state");
        }
        Ok(AppendMessageReceipt {
            workspace_id: scope.workspace.get().to_string(),
            workspace_epoch: scope.epoch.get().to_string(),
            message_id: receipt.request_id.get().to_string(),
            revision: receipt.revision,
        })
    }

    pub(crate) fn create_workspace(&self, title: &str, revision: u64) -> Result<(), &'static str> {
        let title = title.trim();
        if title.is_empty() || title.encode_utf16().count() > 256 || revision > MAX_REVISION {
            return Err("native workspace request refused");
        }
        let snapshot = self.snapshot()?;
        if snapshot.revision != revision {
            return Err("native workspace revision conflict");
        }
        let mut highest_id = 0;
        let mut highest_epoch = 0;
        for workspace in &snapshot.workspaces {
            highest_id =
                highest_id.max(id(&workspace.id).ok_or("native workspace identity invalid")?);
            highest_epoch = highest_epoch
                .max(id(&workspace.workspace_epoch).ok_or("native workspace identity invalid")?);
        }
        let next_id = highest_id
            .checked_add(1)
            .and_then(WorkspaceId::new)
            .ok_or("native workspace identity exhausted")?;
        let next_epoch = highest_epoch
            .checked_add(1)
            .and_then(WorkspaceEpoch::new)
            .ok_or("native workspace epoch exhausted")?;
        // No workspace is deleted by this catalog, so maxima are durable.
        // A concurrent mutation changes the global revision: exactly one
        // attempt commits, the stale caller must refresh (never retry).
        self.with_catalog(|catalog| {
            catalog
                .create_workspace(revision, next_id, next_epoch, title, 6)
                .map(|_| ())
                .map_err(|_| "native workspace creation not confirmed; refresh state")
        })
    }

    pub(crate) fn select_workspace(
        &self,
        workspace: &str,
        epoch: &str,
        revision: u64,
    ) -> Result<(), &'static str> {
        let (target, _) = scope(workspace, epoch, revision)?;
        let snapshot = self.snapshot()?;
        if snapshot.revision != revision
            || snapshot.selected_workspace_id.as_deref() == Some(workspace)
            || !snapshot_has_scope(&snapshot, workspace, epoch)
        {
            return Err("native workspace selection refused");
        }
        #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
        let _lsp_scope_transition = self.lsp.revoke_before_workspace_change()?;
        self.with_catalog(|catalog| {
            catalog
                .select_workspace(revision, Some(target))
                .map(|_| ())
                .map_err(|_| "native workspace selection not confirmed; refresh state")
        })
    }

    pub(crate) fn queue(
        &self,
        workspace: &str,
        epoch: &str,
        revision: u64,
    ) -> Result<(), &'static str> {
        let (workspace, epoch) = scope(workspace, epoch, revision)?;
        // The catalog owns global IDs, workspace epochs, exact CAS and
        // commits. No renderer command construction or external launch.
        self.with_catalog(|catalog| {
            catalog
                .queue_local(workspace, epoch, revision)
                .map(|_| ())
                .map_err(|_| "native queue not confirmed; refresh state")
        })
    }

    pub(crate) fn cancel(
        &self,
        workspace: &str,
        epoch: &str,
        run: &str,
        revision: u64,
    ) -> Result<(), &'static str> {
        let (workspace, epoch) = scope(workspace, epoch, revision)?;
        let run = id(run)
            .and_then(RunId::new)
            .ok_or("native request refused")?;
        let key = RunKey {
            workspace,
            epoch,
            run,
        };
        self.with_catalog(|catalog| {
            catalog
                .cancel_queued_local(key, revision)
                .map(|_| ())
                .map_err(|_| "native cancellation not confirmed; refresh state")
        })
    }

    #[cfg(feature = "native-smoke")]
    pub(crate) fn shutdown_smoke(self) -> Result<(), &'static str> {
        let catalog = self
            .catalog
            .lock()
            .map_err(|_| "native catalog unavailable")?
            .take()
            .ok_or("native catalog already closed")?;
        catalog
            .shutdown()
            .map_err(|_| "native catalog shutdown unavailable")
    }

    #[cfg(test)]
    fn shutdown(self) {
        #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
        self.plugins.shutdown().unwrap();
        #[cfg(feature = "native-smoke")]
        self.shutdown_smoke().unwrap();
        #[cfg(feature = "native-model-runtime")]
        self.model.shutdown().unwrap();
        #[cfg(all(not(feature = "native-smoke"), not(feature = "native-model-runtime")))]
        {
            let catalog = match Arc::try_unwrap(self.catalog) {
                Ok(catalog) => catalog,
                Err(_) => panic!("test catalog still referenced"),
            };
            catalog.shutdown().unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
                "pixh-catalog-adapter-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(feature = "native-smoke")]
    #[test]
    fn smoke_revokes_retained_host_clone_and_reopens_same_profile() {
        let scratch = Scratch::new();
        let path = scratch.0.join("app");
        let host = NativeHost::open(&path).unwrap();
        let old_state = host.clone();
        host.queue("1", "1", 2).unwrap();
        host.shutdown_smoke().unwrap();
        assert!(old_state.snapshot().is_err());
        assert!(old_state.queue("1", "1", 3).is_err());
        let reopened = NativeHost::open(&path).unwrap();
        assert_eq!(reopened.snapshot().unwrap().revision, 3);
        assert_eq!(reopened.snapshot().unwrap().runs.len(), 1);
        assert!(old_state.cancel("1", "1", "1", 3).is_err());
        reopened.shutdown_smoke().unwrap();
        assert!(old_state.shutdown_smoke().is_err());
    }

    #[test]
    fn canonical_decimal_ids() {
        for bad in [
            "",
            "0",
            "01",
            "+1",
            " 1",
            "-1",
            "1.0",
            "18446744073709551616",
        ] {
            assert_eq!(id(bad), None);
        }
        assert_eq!(id("18446744073709551615"), Some(u64::MAX));
        assert!(scope("1", "1", MAX_REVISION + 1).is_err());
    }

    #[test]
    fn snapshot_scope_matches_only_exact_canonical_pairs() {
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        let mut snapshot = host.snapshot().unwrap();
        host.shutdown();
        let mut row = snapshot.workspaces.pop().unwrap();
        let candidates = [
            "",
            "0",
            "01",
            "+1",
            " 1",
            "1 ",
            "-1",
            "1.0",
            "１",
            "1",
            "2",
            "18446744073709551615",
            "18446744073709551616",
        ];
        for workspace in ["1", "2", "18446744073709551615"] {
            for epoch in ["1", "2", "18446744073709551615"] {
                let (target, target_epoch) = scope(workspace, epoch, 2).unwrap();
                assert!(!snapshot_has_scope(&snapshot, workspace, epoch));
                for row_id in candidates {
                    for row_epoch in candidates {
                        row.id = row_id.to_owned();
                        row.workspace_epoch = row_epoch.to_owned();
                        snapshot.workspaces.push(row.clone());
                        let old_predicate = id(row_id) == Some(target.get())
                            && id(row_epoch) == Some(target_epoch.get());
                        assert_eq!(
                            snapshot_has_scope(&snapshot, workspace, epoch),
                            old_predicate,
                            "requested ({workspace}, {epoch}), row ({row_id}, {row_epoch})"
                        );
                        snapshot.workspaces.pop();
                    }
                }
            }
        }
        // Matching workspace and epoch on different rows is insufficient.
        row.id = "1".to_owned();
        row.workspace_epoch = "2".to_owned();
        snapshot.workspaces.push(row.clone());
        row.id = "2".to_owned();
        row.workspace_epoch = "1".to_owned();
        snapshot.workspaces.push(row.clone());
        assert!(!snapshot_has_scope(&snapshot, "1", "1"));
        row.id = "1".to_owned();
        snapshot.workspaces.push(row);
        assert!(snapshot_has_scope(&snapshot, "1", "1"));
    }

    #[test]
    fn real_catalog_bootstrap_global_queue_cancel_and_reopen() {
        let scratch = Scratch::new();
        let path = scratch.0.join("app");
        let host = NativeHost::open(&path).unwrap();
        let first = host.snapshot().unwrap();
        assert_eq!(first.revision, 2);
        assert_eq!(first.selected_workspace_id.as_deref(), Some("1"));
        assert_eq!(first.workspaces[0].title, DEFAULT_TITLE);
        assert!(first.capabilities.teams && !first.capabilities.runtime);
        assert!(host.queue("1", "2", first.revision).is_err());
        host.queue("1", "1", first.revision).unwrap();
        assert!(host.queue("1", "1", first.revision).is_err());
        let queued = host.snapshot().unwrap();
        assert_eq!(queued.revision, 3);
        assert_eq!(queued.runs.len(), 1);
        assert_eq!(queued.runs[0].phase, "queued");
        assert_eq!(queued.runs[0].result_state, "none");
        let run = &queued.runs[0].id;
        assert!(host.cancel("1", "2", run, queued.revision).is_err());
        assert!(host.cancel("1", "1", run, 2).is_err());
        host.cancel("1", "1", run, queued.revision).unwrap();
        let closed = host.snapshot().unwrap();
        assert_eq!(closed.revision, 4);
        assert_eq!(closed.runs[0].phase, "closed");
        assert!(closed.runs[0].cancel_requested);
        host.shutdown();
        let reopened = NativeHost::open(&path).unwrap();
        assert_eq!(reopened.snapshot().unwrap(), closed);
        reopened.shutdown();
    }

    #[cfg(feature = "native-anthropic-model-runtime")]
    #[test]
    fn explicit_protocol_host_reopens_history_without_legacy_model_or_provider_access() {
        let scratch = Scratch::new();
        let path = scratch.0.join("app");
        let host = NativeHost::open(&path).unwrap();
        let message = host
            .append_user_message("1", "1", 2, "protocol fixture")
            .unwrap();
        host.shutdown();
        let actor = CatalogActor::open(
            HostProfile::open(&path).unwrap(),
            HostCapabilities::default(),
        )
        .unwrap();
        actor.enable_model_runtime(message.revision).unwrap();
        let preview = actor
            .preview_protocol_model_migration(message.revision)
            .unwrap();
        actor
            .migrate_protocol_model_for_native_setup(preview)
            .unwrap();
        actor.shutdown().unwrap();

        let host = NativeHost::open(&path).unwrap();
        assert!(!host.model.legacy_model_available());
        assert_eq!(host.snapshot().unwrap().revision, message.revision);
        assert!(!host.snapshot().unwrap().capabilities.runtime);
        let wire = host.snapshot_wire().unwrap();
        assert_eq!(wire["capabilities"]["protocolModelSetup"], true);
        assert_eq!(wire["capabilities"]["runtime"], false);
        for key in [
            "modelSetup",
            "piSession",
            "modelRecovery",
            "modelDisconnect",
            "modelProfileLifecycle",
            "modelLocalTransport",
        ] {
            assert!(wire["capabilities"].get(key).is_none());
        }
        let page = host
            .read_transcript("1", "1", message.revision, 0, 10)
            .unwrap();
        assert_eq!(page.entries[0].id, message.message_id);
        assert_eq!(page.entries[0].text, "protocol fixture");
        assert!(HostProfile::open(&path).is_err());
        host.shutdown();
        assert!(
            !path
                .join("profile-v1")
                .join("provider-profiles-v1.sqlite3")
                .exists()
        );
    }

    #[test]
    fn preexisting_catalog_and_selection_are_not_replaced() {
        let scratch = Scratch::new();
        let path = scratch.0.join("app");
        let profile = HostProfile::open(&path).unwrap();
        let catalog = CatalogActor::open(profile, HostCapabilities::default()).unwrap();
        let first = catalog
            .create_workspace(
                0,
                WorkspaceId::new(9).unwrap(),
                WorkspaceEpoch::new(7).unwrap(),
                "Alpha",
                2,
            )
            .unwrap();
        let second = catalog
            .create_workspace(
                first,
                WorkspaceId::new(8).unwrap(),
                WorkspaceEpoch::new(6).unwrap(),
                "Beta",
                2,
            )
            .unwrap();
        let selected = catalog
            .select_workspace(second, Some(WorkspaceId::new(9).unwrap()))
            .unwrap();
        let expected = catalog.snapshot().unwrap();
        catalog.shutdown().unwrap();
        let host = NativeHost::open(&path).unwrap();
        assert_eq!(host.snapshot().unwrap(), expected);
        host.queue("8", "6", selected).unwrap();
        let actual = host.snapshot().unwrap();
        assert_eq!(actual.selected_workspace_id.as_deref(), Some("9"));
        assert_eq!(actual.runs[0].workspace_id, "8");
        assert_eq!(actual.runs[0].workspace_epoch, "6");
        assert!(
            host.cancel("9", "7", &actual.runs[0].id, actual.revision)
                .is_err()
        );
        host.create_workspace("Gamma", actual.revision).unwrap();
        let added = host.snapshot().unwrap();
        let next = added
            .workspaces
            .iter()
            .find(|w| w.title == "Gamma")
            .unwrap();
        assert_eq!(
            (next.id.as_str(), next.workspace_epoch.as_str()),
            ("10", "8")
        );
        assert_eq!(added.selected_workspace_id.as_deref(), Some("9"));
        assert!(host.select_workspace("10", "10", added.revision).is_err());
        host.select_workspace("10", "8", added.revision).unwrap();
        assert_eq!(
            host.snapshot().unwrap().selected_workspace_id.as_deref(),
            Some("10")
        );
        host.shutdown();
    }
    #[test]
    fn create_and_select_workspace_use_global_cas_without_auto_selection() {
        let scratch = Scratch::new();
        let path = scratch.0.join("app");
        let host = NativeHost::open(&path).unwrap();
        let initial = host.snapshot().unwrap();
        let wire = host.snapshot_wire().unwrap();
        assert_eq!(wire["capabilities"]["workspaces"], true);
        let mut restored = wire.clone();
        restored["capabilities"]
            .as_object_mut()
            .unwrap()
            .remove("workspaces");
        #[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
        restored["capabilities"]
            .as_object_mut()
            .unwrap()
            .remove("transcript");
        #[cfg(feature = "native-model-runtime")]
        {
            assert_eq!(wire["capabilities"]["transcriptWindow"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("transcriptWindow");
            assert_eq!(wire["capabilities"]["piSession"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("piSession");
            assert_eq!(wire["capabilities"]["modelListing"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("modelListing");
            assert_eq!(wire["capabilities"]["modelSetup"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("modelSetup");
            assert_eq!(wire["capabilities"]["modelLocalTransport"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("modelLocalTransport");
            assert_eq!(wire["capabilities"]["modelRecovery"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("modelRecovery");
            assert_eq!(wire["capabilities"]["modelDisconnect"], true);
            assert_eq!(wire["capabilities"]["modelProfileLifecycle"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("modelDisconnect");
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("modelProfileLifecycle");
        }
        #[cfg(all(feature = "native-plugin-management", target_os = "linux"))]
        {
            assert!(host.plugins.ready());
            assert_eq!(wire["capabilities"]["pluginManagement"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("pluginManagement");
        }
        #[cfg(not(all(feature = "native-plugin-management", target_os = "linux")))]
        assert!(wire["capabilities"].get("pluginManagement").is_none());
        #[cfg(all(feature = "native-lsp-reviewed-host", target_os = "linux"))]
        {
            assert!(host.lsp.ready());
            assert_eq!(wire["capabilities"]["nativeLsp"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("nativeLsp");
        }
        #[cfg(not(all(feature = "native-lsp-reviewed-host", target_os = "linux")))]
        assert!(wire["capabilities"].get("nativeLsp").is_none());
        #[cfg(feature = "native-model-discovery")]
        {
            assert_eq!(wire["capabilities"]["modelDiscovery"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("modelDiscovery");
        }
        #[cfg(not(feature = "native-model-discovery"))]
        assert!(wire["capabilities"].get("modelDiscovery").is_none());
        #[cfg(feature = "native-anthropic-model-runtime")]
        {
            assert_eq!(wire["capabilities"]["protocolModelSetup"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("protocolModelSetup");
        }
        #[cfg(not(feature = "native-anthropic-model-runtime"))]
        assert!(wire["capabilities"].get("protocolModelSetup").is_none());
        #[cfg(not(feature = "native-model-runtime"))]
        assert!(wire["capabilities"].get("transcriptWindow").is_none());
        #[cfg(not(feature = "native-model-runtime"))]
        assert!(wire["capabilities"].get("modelListing").is_none());
        #[cfg(not(feature = "native-model-runtime"))]
        assert!(wire["capabilities"].get("modelLocalTransport").is_none());
        #[cfg(not(feature = "native-model-runtime"))]
        assert!(wire["capabilities"].get("modelDisconnect").is_none());
        #[cfg(not(feature = "native-model-runtime"))]
        assert!(wire["capabilities"].get("modelProfileLifecycle").is_none());
        #[cfg(feature = "native-team-product")]
        {
            assert_eq!(wire["capabilities"]["teamSetup"], true);
            restored["capabilities"]
                .as_object_mut()
                .unwrap()
                .remove("teamSetup");
        }
        #[cfg(not(feature = "native-team-product"))]
        assert!(wire["capabilities"].get("teamSetup").is_none());
        assert!(wire["capabilities"].get("teamCatalog").is_none());
        assert!(wire["capabilities"].get("teamManualLifecycle").is_none());
        #[cfg(feature = "native-team-execution-product")]
        {
            for key in ["teamExecutionSetup", "teamExecutionActions"] {
                assert_eq!(wire["capabilities"][key], true);
                restored["capabilities"]
                    .as_object_mut()
                    .unwrap()
                    .remove(key);
            }
        }
        #[cfg(not(feature = "native-team-execution-product"))]
        for key in ["teamExecutionSetup", "teamExecutionActions"] {
            assert!(wire["capabilities"].get(key).is_none());
        }
        assert_eq!(restored, serde_json::to_value(initial).unwrap());
        assert!(host.create_workspace("   ", 2).is_err());
        assert!(host.create_workspace(&"😀".repeat(129), 2).is_err());
        let first = host.clone();
        let second = host.clone();
        let one = std::thread::spawn(move || first.create_workspace(" Alpha ", 2));
        let two = std::thread::spawn(move || second.create_workspace(" Beta ", 2));
        let results = [one.join().unwrap(), two.join().unwrap()];
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        let created = host.snapshot().unwrap();
        assert_eq!(created.revision, 3);
        assert_eq!(created.workspaces.len(), 2);
        assert_eq!(created.selected_workspace_id.as_deref(), Some("1"));
        assert_eq!(created.workspaces[1].id, "2");
        assert_eq!(created.workspaces[1].workspace_epoch, "2");
        assert!(matches!(
            created.workspaces[1].title.as_str(),
            "Alpha" | "Beta"
        ));
        assert!(host.select_workspace("2", "1", 3).is_err());
        assert!(host.select_workspace("2", "2", 2).is_err());
        assert!(host.select_workspace("1", "1", 3).is_err());
        host.select_workspace("2", "2", 3).unwrap();
        let selected = host.snapshot().unwrap();
        assert_eq!(selected.revision, 4);
        assert_eq!(selected.selected_workspace_id.as_deref(), Some("2"));
        host.shutdown();
        let reopened = NativeHost::open(&path).unwrap();
        assert_eq!(reopened.snapshot().unwrap(), selected);
        reopened.shutdown();
    }
    #[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
    #[test]
    fn native_transcript_is_scoped_cas_bound_and_reopens_exactly() {
        let scratch = Scratch::new();
        let path = scratch.0.join("app");
        let host = NativeHost::open(&path).unwrap();
        assert_eq!(
            host.snapshot_wire().unwrap()["capabilities"]["transcript"],
            true
        );
        let first = host.read_transcript("1", "1", 2, 0, 1).unwrap();
        assert!(first.entries.is_empty());
        assert_eq!(first.revision, 2);
        assert!(host.read_transcript("1", "2", 2, 0, 1).is_err());
        assert!(host.read_transcript("1", "1", 2, 0, 0).is_err());
        assert!(host.read_transcript("1", "1", 2, 0, 101).is_err());
        assert!(host.append_user_message("1", "1", 2, " ").is_err());
        assert!(host.append_user_message("1", "1", 2, "a\0b").is_err());
        assert!(
            host.append_user_message("1", "1", 2, &"😀".repeat(501))
                .is_err()
        );
        assert!(
            host.append_user_message("1", "2", 2, "wrong epoch")
                .is_err()
        );
        let message = " 你好\nhello ";
        let one = host.append_user_message("1", "1", 2, message).unwrap();
        assert_eq!(one.revision, 3);
        assert_eq!(one.workspace_id, "1");
        assert_eq!(one.workspace_epoch, "1");
        assert!(host.append_user_message("1", "1", 2, message).is_err());
        let two = host.append_user_message("1", "1", 3, message).unwrap();
        assert_ne!(one.message_id, two.message_id);
        assert_eq!(two.revision, 4);
        assert!(host.read_transcript("1", "1", 3, 0, 1).is_err());
        assert!(host.read_transcript("1", "1", 4, 2, 1).is_err());
        let first = host.read_transcript("1", "1", 4, 0, 1).unwrap();
        assert_eq!(first.entries.len(), 1);
        assert_eq!(first.entries[0].id, one.message_id);
        assert_eq!(first.entries[0].text, message);
        assert_eq!(first.entries[0].role, "user");
        assert_eq!(first.entries[0].reply_to, None);
        assert_eq!(first.next_after_revision, Some(3));
        let second = host.read_transcript("1", "1", 4, 3, 1).unwrap();
        assert_eq!(second.entries[0].id, two.message_id);
        assert_eq!(second.entries[0].text, message);
        assert_eq!(second.next_after_revision, None);
        host.create_workspace("Other", 4).unwrap();
        assert!(host.read_transcript("2", "2", 5, 0, 1).is_err());
        assert!(host.append_user_message("2", "2", 5, "inactive").is_err());
        host.select_workspace("2", "2", 5).unwrap();
        assert!(host.read_transcript("1", "1", 6, 0, 1).is_err());
        assert!(host.append_user_message("1", "1", 6, "inactive").is_err());
        assert!(
            host.read_transcript("2", "2", 6, 0, 1)
                .unwrap()
                .entries
                .is_empty()
        );
        host.select_workspace("1", "1", 6).unwrap();
        let expected = host.read_transcript("1", "1", 7, 0, 10).unwrap();
        assert_eq!(expected.entries.len(), 2);
        host.shutdown();
        let reopened = NativeHost::open(&path).unwrap();
        assert_eq!(
            reopened.read_transcript("1", "1", 7, 0, 10).unwrap(),
            expected
        );
        reopened.shutdown();
    }
    #[cfg(any(not(feature = "native-smoke"), feature = "native-transcript-smoke"))]
    #[test]
    fn ordinary_native_host_preserves_explicitly_migrated_catalog_without_activation() {
        use pixh_host::HostError;
        use pixh_store::StoreError;

        // Read only this synthetic catalog while holding the actual sole
        // profile lock. Comparing bytes detects an implicit codec version
        // change even if the ordinary snapshot looks identical.
        fn catalog_bytes(path: &Path) -> Vec<u8> {
            let profile = HostProfile::open(path).unwrap();
            fs::read(profile.root().join("catalog-v2.sqlite3")).unwrap()
        }
        let scratch = Scratch::new();
        let path = scratch.0.join("app");
        let scope = TranscriptScope {
            workspace: WorkspaceId::new(1).unwrap(),
            epoch: WorkspaceEpoch::new(1).unwrap(),
        };
        let caps = HostCapabilities {
            runtime: false,
            teams: true,
        };
        let host = NativeHost::open(&path).unwrap();
        let message = host
            .append_user_message("1", "1", 2, "legacy inline")
            .unwrap();
        let before = host.snapshot().unwrap();
        let initial_page = host.read_transcript("1", "1", 3, 0, 10).unwrap();
        assert_eq!(initial_page.entries[0].id, message.message_id);
        // An explicit upgrade must never obtain a second owner while the
        // ordinary host holds the disposable profile.
        assert!(matches!(HostProfile::open(&path), Err(HostError::Occupied)));
        host.shutdown();

        // Ordinary restart must not implicitly admit body or team storage.
        let host = NativeHost::open(&path).unwrap();
        assert_eq!(host.snapshot().unwrap(), before);
        assert_eq!(
            host.read_transcript("1", "1", 3, 0, 10).unwrap(),
            initial_page
        );
        host.shutdown();
        assert!(matches!(
            CatalogActor::open_with_team_catalog(HostProfile::open(&path).unwrap(), caps),
            Err(StoreError::MigrationRequired)
        ));
        let ordinary = CatalogActor::open(HostProfile::open(&path).unwrap(), caps).unwrap();
        let long_text = "😀".repeat(MAX_TRANSCRIPT_TEXT_BYTES / 4 + 1);
        assert!(matches!(
            ordinary.append_user_message_body_local(3, scope, &long_text),
            Err(StoreError::MigrationRequired)
        ));
        assert_eq!(ordinary.snapshot().unwrap(), before);
        ordinary.shutdown().unwrap();

        // Only the trusted, explicit test upgrade can admit body storage.
        let body =
            CatalogActor::open_with_body_storage(HostProfile::open(&path).unwrap(), caps).unwrap();
        assert_eq!(body.snapshot().unwrap(), before);
        let long_receipt = body
            .append_user_message_body_local(3, scope, &long_text)
            .unwrap();
        let upgraded = body.snapshot().unwrap();
        assert_eq!(upgraded.revision, 4);
        assert_eq!(long_receipt.intent, None);
        body.shutdown().unwrap();
        let body_bytes = catalog_bytes(&path);

        let host = NativeHost::open(&path).unwrap();
        let page = host.read_transcript("1", "1", 4, 0, 10).unwrap();
        assert_eq!(host.snapshot().unwrap(), upgraded);
        assert_eq!(page.entries[0], initial_page.entries[0]);
        assert_eq!(
            page.entries[1].id,
            long_receipt.request_id.get().to_string()
        );
        assert_eq!(page.entries[1].text, long_text);
        #[cfg(not(feature = "native-model-runtime"))]
        assert_eq!(
            host.append_user_message("1", "1", 4, &long_text),
            Err("native message text refused")
        );
        #[cfg(feature = "native-model-runtime")]
        assert_eq!(
            host.append_user_message(
                "1",
                "1",
                4,
                &"x".repeat(pixh_store::MAX_USER_BODY_BYTES + 1)
            ),
            Err("native message text refused")
        );
        assert_eq!(host.snapshot().unwrap(), upgraded);
        host.shutdown();
        assert_eq!(catalog_bytes(&path), body_bytes);

        // Explicit v3 -> v4 admission keeps journal and transcript intact.
        // The subsequent ordinary native open remains runtime-disabled and
        // does not expose the optional team catalog capability.
        let team =
            CatalogActor::open_with_team_catalog(HostProfile::open(&path).unwrap(), caps).unwrap();
        assert_eq!(team.snapshot().unwrap(), upgraded);
        team.shutdown().unwrap();
        let team_bytes = catalog_bytes(&path);
        assert_ne!(team_bytes, body_bytes);
        let host = NativeHost::open(&path).unwrap();
        assert_eq!(host.snapshot().unwrap(), upgraded);
        assert_eq!(host.read_transcript("1", "1", 4, 0, 10).unwrap(), page);
        let wire = host.snapshot_wire().unwrap();
        assert_eq!(wire["capabilities"]["runtime"], false);
        assert_eq!(wire["capabilities"]["teams"], true); // local queue only
        assert!(wire["capabilities"].get("teamCatalog").is_none());
        assert_eq!(wire["capabilities"]["transcript"], true);
        assert!(matches!(HostProfile::open(&path), Err(HostError::Occupied)));
        host.shutdown();
        let reopened = NativeHost::open(&path).unwrap();
        assert_eq!(reopened.snapshot().unwrap(), upgraded);
        assert_eq!(reopened.read_transcript("1", "1", 4, 0, 10).unwrap(), page);
        reopened.shutdown();
        assert_eq!(catalog_bytes(&path), team_bytes);
        #[cfg(feature = "native-model-runtime")]
        {
            let host = NativeHost::open(&path).unwrap();
            assert!(!host.snapshot().unwrap().capabilities.runtime);
            let receipt = host.append_user_message("1", "1", 4, &long_text).unwrap();
            assert_eq!(receipt.revision, 5);
            assert_eq!(
                host.read_transcript("1", "1", 5, 0, 10).unwrap().entries[2].text,
                long_text
            );
            assert!(!host.snapshot().unwrap().capabilities.runtime);
            host.shutdown();
        }
    }

    #[cfg(all(feature = "native-smoke", not(feature = "native-transcript-smoke")))]
    #[test]
    fn private_smoke_does_not_advertise_transcript() {
        let scratch = Scratch::new();
        let host = NativeHost::open(&scratch.0.join("app")).unwrap();
        assert!(
            host.snapshot_wire().unwrap()["capabilities"]
                .get("transcript")
                .is_none()
        );
        host.shutdown();
    }
}
