#[path = "../src/native_consent.rs"]
mod native_consent;

#[cfg(all(target_os = "linux", feature = "native-project-storage-migration"))]
#[test]
fn actual_storage_preview_binds_native_text_and_denial_leaves_v5_unchanged() {
    use pixh_core::{WorkspaceEpoch, WorkspaceId};
    use pixh_host::HostProfile;
    use pixh_store::{CatalogActor, HostCapabilities};
    use pixh_team::Scope;
    use std::{
        fs,
        io::ErrorKind,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let scratch = loop {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "pixh-native-migration-consent-{}-{next}",
            std::process::id()
        ));
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => break Scratch(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("private fixture unavailable: {error}"),
        }
    };
    let profile = HostProfile::open(&scratch.0).unwrap();
    let root = profile.root().to_owned();
    let actor = CatalogActor::open(profile, HostCapabilities::default()).unwrap();
    let scope = Scope {
        workspace: WorkspaceId::new(1).unwrap(),
        epoch: WorkspaceEpoch::new(1).unwrap(),
    };
    actor
        .create_workspace(0, scope.workspace, scope.epoch, "Migration fixture", 2)
        .unwrap();
    actor.select_workspace(1, Some(scope.workspace)).unwrap();
    actor.enable_team_catalog(2).unwrap();
    actor.enable_team_execution(2).unwrap();
    actor.shutdown().unwrap();
    let exact_before = fs::read(root.join("catalog-v2.sqlite3")).unwrap();
    let actor = CatalogActor::open(
        HostProfile::open(&scratch.0).unwrap(),
        HostCapabilities::default(),
    )
    .unwrap();
    let preview = actor.preview_project_storage_migration(scope, 2).unwrap();
    assert!(
        native_consent::ConsentText::project_storage_migration_preview(&preview, scope, 2)
            .is_some()
    );
    assert!(
        native_consent::ConsentText::project_storage_migration_preview(&preview, scope, 3)
            .is_none()
    );
    assert!(
        native_consent::ConsentText::project_storage_migration_preview(
            &preview,
            Scope {
                workspace: scope.workspace,
                epoch: WorkspaceEpoch::new(2).unwrap()
            },
            2
        )
        .is_none()
    );
    assert_eq!(preview.deny().revision, 2);
    actor.shutdown().unwrap();
    assert_eq!(
        fs::read(root.join("catalog-v2.sqlite3")).unwrap(),
        exact_before
    );
    assert!(
        !root
            .join("catalog-v5.pre-project-tool-product-backup.sqlite3")
            .exists()
    );
}

// Exercise the same standalone module's real bootstrap entrypoint. A fresh
// synthetic ordinary profile must take the non-dialog path even without GTK
// initialized, retaining one lease. The separate v7 runtime test owns actual
// verified v7 preview/denial/approval coverage.
#[cfg(all(target_os = "linux", feature = "native-compatible-v7-startup"))]
#[test]
fn actual_ordinary_bootstrap_retains_lease_without_native_dialog() {
    use pixh_host::HostProfile;
    use pixh_store::HostCapabilities;
    use std::{
        fs,
        io::ErrorKind,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let scratch = loop {
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "pixh-native-v7-ordinary-bootstrap-{}-{next}",
            std::process::id()
        ));
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => break Scratch(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("private fixture unavailable: {error}"),
        }
    };
    let profile = HostProfile::open(&scratch.0).unwrap();
    let actor = native_consent::open_startup_catalog(profile, HostCapabilities::default()).unwrap();
    assert!(HostProfile::open(&scratch.0).is_err());
    assert_eq!(actor.snapshot().unwrap().revision, 0);
    assert_eq!(actor.native_v7_startup_mode(0).unwrap(), None);
    actor.shutdown().unwrap();
    assert!(HostProfile::open(&scratch.0).is_ok());
}
