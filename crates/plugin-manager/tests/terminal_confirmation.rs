#[cfg(target_os = "linux")]
mod linux_pty_tests {
    use std::ffi::CStr;
    use std::fs;
    use std::io::{Read, Write};
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use plugin_contract::{PluginId, PluginManifestV1, SignerId};
    use plugin_manager::{
        ApplyOutcome, ManagerAction, ManagerError, OfferCatalog, PluginManager, ReviewRequest,
    };
    use plugin_package::{
        assemble_verified, sha256_hex, SourceId, TrustStore, TrustedSource, PACKAGE_SIGNATURE_BYTES,
    };
    use ring::signature::{Ed25519KeyPair, KeyPair};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct ScratchDir(PathBuf);
    impl ScratchDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "pixh-pm-pty-{label}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            Self(path)
        }
    }
    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn build_offer(
        trust: &TrustStore,
        source: &SourceId,
        kp: &Ed25519KeyPair,
    ) -> (Vec<u8>, String) {
        let payload = b"\0asm\x01\0\0\0pty";
        let manifest_json = format!(
            concat!(
                r#"{{"schema_version":1,"id":"pixh.plugin.pty","version":"1.0.0","#,
                r#""kind":"core_wasm","abi":"core1_v1","#,
                r#""host_api":{{"major":1,"min_minor":0,"max_minor":1}},"#,
                r#""payload_bytes":{},"payload_sha256":"{}","#,
                r#""signer_id":"pixh_signer","#,
                r#""entrypoints":["redact_context"],"required_capabilities":["redact_context"],"optional_capabilities":[],"#,
                r#""ceilings":{{"input_bytes":4096,"output_bytes":4096,"memory_pages":16,"fuel":100000,"wall_ms":500}},"#,
                r#""license":"MIT","source_sha256":"{}"}}"#
            ),
            payload.len(),
            sha256_hex(payload).as_str(),
            sha256_hex(b"pty-src").as_str()
        );
        let manifest = PluginManifestV1::decode_canonical(manifest_json.as_bytes()).unwrap();
        let sig = kp.sign(&manifest.signing_message());
        let mut sig_bytes = [0u8; PACKAGE_SIGNATURE_BYTES];
        sig_bytes.copy_from_slice(sig.as_ref());
        let verified =
            assemble_verified(source, manifest_json.as_bytes(), payload, sig_bytes, trust).unwrap();
        (
            verified.frame_bytes().to_vec(),
            verified.pack_sha256().as_str().to_owned(),
        )
    }

    fn make_fixtures() -> (TrustStore, OfferCatalog, PluginId) {
        let kp = Ed25519KeyPair::from_seed_unchecked(&[0x55; 32]).unwrap();
        let mut pk = [0u8; 32];
        pk.copy_from_slice(kp.public_key().as_ref());
        let source = SourceId::parse("local_pixh").unwrap();
        let plugin_id = PluginId::parse("pixh.plugin.pty").unwrap();
        let trust = TrustStore::new([TrustedSource::new(
            source.clone(),
            SignerId::parse("pixh_signer").unwrap(),
            pk,
            [plugin_id.clone()],
        )
        .unwrap()])
        .unwrap();
        let (frame, _sha_str) = build_offer(&trust, &source, &kp);
        let offers = OfferCatalog::from_signed_offers(&[(source, frame)], &trust).unwrap();
        (trust, offers, plugin_id)
    }

    fn run_in_pty(approve: bool) -> (bool, usize) {
        let dir = ScratchDir::new(if approve { "approve" } else { "cancel" });
        let (child_trust, child_offers, child_plugin_id) = make_fixtures();
        let (parent_trust, parent_offers, _) = make_fixtures();

        // Allocate a real Linux PTY pair so the child exercises the public
        // interactive terminal confirmation path without touching parent stdio.
        // SAFETY: POSIX PTY creation APIs are called with valid flags and checked returns.
        let master_fd = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
        assert!(master_fd >= 0);
        let mut master = unsafe { fs::File::from_raw_fd(master_fd) };
        assert_eq!(unsafe { libc::grantpt(master_fd) }, 0);
        assert_eq!(unsafe { libc::unlockpt(master_fd) }, 0);
        let slave_name_ptr = unsafe { libc::ptsname(master_fd) };
        assert!(!slave_name_ptr.is_null());
        let slave_name = unsafe { CStr::from_ptr(slave_name_ptr) }.to_owned();

        // Flush stdio and fork a short-lived child bound exclusively to the PTY slave.
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        // SAFETY: Child performs dup2 to the freshly opened PTY slave, opens
        // its own PluginManager/LocalOwner in that process, runs
        // confirm_on_terminal + apply_reviewed, then exits via libc::_exit.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            drop(master);
            let slave_fd = unsafe { libc::open(slave_name.as_ptr(), libc::O_RDWR) };
            if slave_fd < 0 {
                unsafe { libc::_exit(2) };
            }
            let _slave_guard = unsafe { OwnedFd::from_raw_fd(slave_fd) };
            if unsafe { libc::dup2(slave_fd, libc::STDIN_FILENO) } < 0
                || unsafe { libc::dup2(slave_fd, libc::STDERR_FILENO) } < 0
            {
                unsafe { libc::_exit(3) };
            }
            let Ok((mut mgr, owner)) = PluginManager::open(&dir.0, child_trust, child_offers)
            else {
                unsafe { libc::_exit(6) };
            };
            let Ok(inv0) = mgr.inventory(&owner) else {
                unsafe { libc::_exit(7) };
            };
            let proposed = inv0.offers[0].pack_sha256.clone();
            let Ok(review) = mgr.stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: format!("{:032x}", if approve { 1 } else { 2 }),
                    displayed_stamp: inv0.stamp.unwrap(),
                    action: ManagerAction::Install,
                    plugin_id: child_plugin_id,
                    expected_previous_pack_sha256: None,
                    proposed_next_pack_sha256: Some(proposed),
                },
            ) else {
                unsafe { libc::_exit(8) };
            };
            let code = match owner.confirm_on_terminal(&review) {
                Ok(conf) => match mgr.apply_reviewed(&owner, conf) {
                    Ok(rec) if rec.outcome == ApplyOutcome::Applied => 0,
                    Err(ManagerError::Denied) => 10,
                    _ => 4,
                },
                Err(_) => 5,
            };
            unsafe { libc::_exit(code) };
        }

        // Read the child's prompt from the PTY master to extract the exact review digest.
        let mut prompt_buf = Vec::new();
        let mut chunk = [0u8; 512];
        let prompt_marker = b"then Enter:";
        while !prompt_buf
            .windows(prompt_marker.len())
            .any(|w| w == prompt_marker)
        {
            let n = master.read(&mut chunk).unwrap();
            assert!(n > 0, "PTY closed before confirmation prompt");
            prompt_buf.extend_from_slice(&chunk[..n]);
        }
        let prompt_text = String::from_utf8_lossy(&prompt_buf);
        let expected_sha = prompt_text
            .split("Type approve ")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .expect("review digest in PTY prompt");
        assert_eq!(expected_sha.len(), 64);

        let line = if approve {
            format!("approve {expected_sha}\n")
        } else {
            format!("cancel {expected_sha}\n")
        };
        master.write_all(line.as_bytes()).unwrap();
        master.flush().unwrap();

        // Drain PTY output to avoid filling the PTY buffer before child exits.
        let mut drained = Vec::new();
        let _ = master.read_to_end(&mut drained);
        drop(master);

        let mut status: libc::c_int = 0;
        let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
        assert_eq!(waited, pid);
        let exit_code = if libc::WIFEXITED(status) {
            libc::WEXITSTATUS(status)
        } else {
            -1
        };
        assert_eq!(exit_code, if approve { 0 } else { 10 });

        let (mgr, owner) = PluginManager::open(&dir.0, parent_trust, parent_offers).unwrap();
        let inv_after = mgr.inventory(&owner).unwrap();
        (!inv_after.installed.is_empty(), inv_after.installed.len())
    }

    #[test]
    fn real_pty_approve_persists_and_cancel_writes_nothing() {
        let (installed, count) = run_in_pty(true);
        assert!(installed);
        assert_eq!(count, 1);

        let (installed_cancel, count_cancel) = run_in_pty(false);
        assert!(!installed_cancel);
        assert_eq!(count_cancel, 0);
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn non_linux_manager_reports_unsupported_platform() {
    use plugin_manager::{ManagerError, OfferCatalog, PluginManager};
    use plugin_package::TrustStore;
    let trust = TrustStore::new([]).unwrap();
    assert!(matches!(
        PluginManager::open(
            std::path::Path::new("must-not-open"),
            trust,
            OfferCatalog::empty()
        ),
        Err(ManagerError::UnsupportedPlatform)
    ));
}
