use std::fs::{self, DirBuilder};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use pixh_host::credentials::{
    CredentialCustodyBackend, CredentialError, CredentialPresence, CredentialVault, SecretValue,
    platform_credential_backend_status,
};
use pixh_host::{HostError, HostProfile};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pixh-host-custody-perf-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let builder = DirBuilder::new();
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

    fn app_root(&self) -> PathBuf {
        self.0.join("app")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn host_profile_single_owner_lock_contention_and_cold_open_perf() {
    let scratch = Scratch::new();
    let root = scratch.app_root();

    let start = Instant::now();
    let profile = HostProfile::open(&root).unwrap();
    let cold_open_ms = start.elapsed().as_secs_f64() * 1000.0;
    println!("PIXH_PERF host_cold_open_ms={cold_open_ms:.3}");
    assert!(cold_open_ms < 10_000.0, "cold open exceeded sanity bound");

    assert!(matches!(HostProfile::open(&root), Err(HostError::Occupied)));

    drop(profile);
    let reopened = HostProfile::open(&root).unwrap();
    assert!(reopened.root().ends_with("profile-v1"));
}

#[cfg(unix)]
#[test]
fn host_profile_rejects_symlink_app_root_and_lock() {
    use std::os::unix::fs::{DirBuilderExt, symlink};

    let scratch = Scratch::new();
    let real_dir = scratch.0.join("real");
    DirBuilder::new().mode(0o700).create(&real_dir).unwrap();

    let linked_root = scratch.0.join("linked-app");
    symlink(&real_dir, &linked_root).unwrap();
    assert!(matches!(
        HostProfile::open(&linked_root),
        Err(HostError::UnsafeProfile)
    ));

    let app = scratch.app_root();
    DirBuilder::new().mode(0o700).create(&app).unwrap();
    let profile_dir = app.join("profile-v1");
    DirBuilder::new().mode(0o700).create(&profile_dir).unwrap();
    let decoy_target = scratch.0.join("decoy-lock-target");
    fs::write(&decoy_target, b"preserve").unwrap();
    symlink(&decoy_target, profile_dir.join("host.lock")).unwrap();
    assert!(matches!(
        HostProfile::open(&app),
        Err(HostError::UnsafeProfile)
    ));
    assert_eq!(fs::read(&decoy_target).unwrap(), b"preserve");
}

#[test]
fn credential_vault_endpoint_switch_wipes_and_reports_truthful_backend() {
    let backend = platform_credential_backend_status();
    assert_eq!(backend.backend, CredentialCustodyBackend::MemoryOnly);
    assert!(!backend.persistent_os_keychain);

    let mut vault = CredentialVault::new();
    let endpoint_a = "https://primary.example.invalid/v1";
    let endpoint_b = "https://redirect.example.invalid/v1";
    let secret = SecretValue::from_utf8_string("sk-integration-secret".to_owned()).unwrap();
    assert_eq!(format!("{secret:?}"), "SecretValue([REDACTED])");

    vault.store(101, endpoint_a, secret).unwrap();
    assert_eq!(vault.status(101, endpoint_a), CredentialPresence::Present);

    let ok = vault
        .with_secret(101, endpoint_a, |s| s == "sk-integration-secret")
        .unwrap();
    assert!(ok);

    assert_eq!(
        vault.with_secret(101, endpoint_b, |_| ()),
        Err(CredentialError::EndpointMismatch)
    );
    assert_eq!(vault.status(101, endpoint_a), CredentialPresence::Missing);
    assert_eq!(
        vault.with_secret(101, endpoint_a, |_| ()),
        Err(CredentialError::Missing)
    );
}
