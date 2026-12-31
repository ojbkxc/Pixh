//! Original desktop adapter: only the unified CatalogActor has durable
//! authority. No model, process, old journal or fallback service is opened.
use pixh_core::{RunId, RunKey, WorkspaceEpoch, WorkspaceId};
use pixh_host::HostProfile;
use pixh_store::{CatalogActor, HostCapabilities, HostSnapshot};
use std::{fs, io, path::Path, sync::Arc};

const MAX_REVISION: u64 = 9_007_199_254_740_991;
const DEFAULT_TITLE: &str = "本地工作区";

#[derive(Clone)]
pub(crate) struct NativeHost {
    catalog: Arc<CatalogActor>,
}

fn id(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > 20 || text.starts_with('0') {
        return None;
    }
    let number = text.parse::<u64>().ok()?;
    (number > 0 && number.to_string() == text).then_some(number)
}

fn scope(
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
        let catalog = CatalogActor::open(
            profile,
            HostCapabilities {
                runtime: false,
                teams: true,
            },
        )
        .map_err(|e| io::Error::other(e.to_string()))?;
        let snapshot = catalog
            .snapshot()
            .map_err(|e| io::Error::other(e.to_string()))?;
        // Only a pristine catalog receives one real default workspace. Do
        // not use an absent selection as a signal to alter existing state.
        if snapshot.revision == 0
            && snapshot.workspaces.is_empty()
            && snapshot.runs.is_empty()
            && snapshot.selected_workspace_id.is_none()
        {
            let id = WorkspaceId::new(1).expect("fixed default workspace");
            let epoch = WorkspaceEpoch::new(1).expect("fixed default epoch");
            let revision = catalog
                .create_workspace(0, id, epoch, DEFAULT_TITLE, 6)
                .map_err(|e| io::Error::other(e.to_string()))?;
            catalog
                .select_workspace(revision, Some(id))
                .map_err(|e| io::Error::other(e.to_string()))?;
        }
        Ok(Self {
            catalog: Arc::new(catalog),
        })
    }

    pub(crate) fn snapshot(&self) -> Result<HostSnapshot, &'static str> {
        self.catalog
            .snapshot()
            .map_err(|_| "native catalog unavailable")
    }

    /// Extend the canonical serialized store view with one native-only
    /// capability. The actor remains authoritative for every journal field;
    /// no renderer object is accepted and no other field can be altered.
    pub(crate) fn snapshot_wire(&self) -> Result<serde_json::Value, &'static str> {
        let mut value =
            serde_json::to_value(self.snapshot()?).map_err(|_| "native snapshot unavailable")?;
        let capabilities = value
            .get_mut("capabilities")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("native snapshot unavailable")?;
        if capabilities
            .insert("workspaces".to_owned(), serde_json::Value::Bool(true))
            .is_some()
        {
            return Err("native snapshot capability collision");
        }
        Ok(value)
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
        self.catalog
            .create_workspace(revision, next_id, next_epoch, title, 6)
            .map(|_| ())
            .map_err(|_| "native workspace creation not confirmed; refresh state")
    }

    pub(crate) fn select_workspace(
        &self,
        workspace: &str,
        epoch: &str,
        revision: u64,
    ) -> Result<(), &'static str> {
        let (target, target_epoch) = scope(workspace, epoch, revision)?;
        let snapshot = self.snapshot()?;
        if snapshot.revision != revision
            || snapshot.selected_workspace_id.as_deref() == Some(workspace)
            || !snapshot.workspaces.iter().any(|w| {
                id(&w.id) == Some(target.get())
                    && id(&w.workspace_epoch) == Some(target_epoch.get())
            })
        {
            return Err("native workspace selection refused");
        }
        self.catalog
            .select_workspace(revision, Some(target))
            .map(|_| ())
            .map_err(|_| "native workspace selection not confirmed; refresh state")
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
        self.catalog
            .queue_local(workspace, epoch, revision)
            .map(|_| ())
            .map_err(|_| "native queue not confirmed; refresh state")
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
        self.catalog
            .cancel_queued_local(key, revision)
            .map(|_| ())
            .map_err(|_| "native cancellation not confirmed; refresh state")
    }

    #[cfg(feature = "native-smoke")]
    pub(crate) fn shutdown_smoke(self) -> Result<(), &'static str> {
        let catalog =
            Arc::try_unwrap(self.catalog).map_err(|_| "native catalog still referenced")?;
        catalog
            .shutdown()
            .map_err(|_| "native catalog shutdown unavailable")
    }

    #[cfg(test)]
    fn shutdown(self) {
        let catalog = match Arc::try_unwrap(self.catalog) {
            Ok(catalog) => catalog,
            Err(_) => panic!("test catalog still referenced"),
        };
        catalog.shutdown().unwrap();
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
}
