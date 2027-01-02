//! End-to-end plugin lifecycle test exercising signed bundles, discovery,
//! permission diff review, PTY terminal confirmation, disable/reopen,
//! upgrade v1.0.0 -> v1.1.0, downgrade rejection, tampered bundle rejection,
//! rollback, and removal tombstone.
//!
//! Note: `PluginManager` is intentionally management-only and excludes
//! `Enable`/`Activate` runtime execution. The reversible state transitions
//! exposed today are `Install` -> `Disable` -> `ReopenInactive` (back to
//! `InstalledInactive`), `Update`, `Rollback`, and `Remove`.

#[cfg(target_os = "linux")]
mod linux_e2e {
    use std::ffi::CStr;
    use std::fs;
    use std::io::{Read, Write};
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use plugin_contract::{Capability, PluginId, PluginManifestV1, Sha256Hex, SignerId};
    use plugin_manager::{
        ApplyOutcome, ManagerAction, ManagerError, OfferCatalog, PluginManager, ReviewRequest,
    };
    use plugin_package::{
        assemble_verified, sha256_hex, InstallState, SourceId, TrustStore, TrustedSource,
        PACKAGE_SIGNATURE_BYTES,
    };
    use ring::signature::{Ed25519KeyPair, KeyPair};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "pixh-pm-e2e-{label}-{}-{}",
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

    fn keypair(seed: [u8; 32]) -> (Ed25519KeyPair, [u8; 32]) {
        let kp = Ed25519KeyPair::from_seed_unchecked(&seed).expect("deterministic Ed25519 seed");
        let mut pk = [0u8; 32];
        pk.copy_from_slice(kp.public_key().as_ref());
        (kp, pk)
    }

    struct BundleSpec<'a> {
        plugin_id: &'a str,
        version: &'a str,
        required_caps: &'a [&'a str],
        optional_caps: &'a [&'a str],
        payload: &'a [u8],
    }

    fn build_signed_bundle(
        kp: &Ed25519KeyPair,
        source: &SourceId,
        spec: &BundleSpec<'_>,
        trust: &TrustStore,
    ) -> (Vec<u8>, Sha256Hex) {
        let req_json = spec
            .required_caps
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(",");
        let opt_json = spec
            .optional_caps
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(",");
        let mut entries: Vec<&str> = spec
            .required_caps
            .iter()
            .chain(spec.optional_caps.iter())
            .copied()
            .collect();
        entries.sort_unstable();
        let entry_json = entries
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(",");
        let manifest_json = format!(
            concat!(
                r#"{{"schema_version":1,"id":"{}","version":"{}","#,
                r#""kind":"core_wasm","abi":"core1_v1","#,
                r#""host_api":{{"major":1,"min_minor":0,"max_minor":1}},"#,
                r#""payload_bytes":{},"payload_sha256":"{}","#,
                r#""signer_id":"pixh_signer","#,
                r#""entrypoints":[{}],"required_capabilities":[{}],"optional_capabilities":[{}],"#,
                r#""ceilings":{{"input_bytes":4096,"output_bytes":4096,"memory_pages":16,"fuel":100000,"wall_ms":500}},"#,
                r#""license":"MIT","source_sha256":"{}"}}"#
            ),
            spec.plugin_id,
            spec.version,
            spec.payload.len(),
            sha256_hex(spec.payload).as_str(),
            entry_json,
            req_json,
            opt_json,
            sha256_hex(b"pixh-e2e-source").as_str()
        );
        let manifest =
            PluginManifestV1::decode_canonical(manifest_json.as_bytes()).expect("canonical");
        let sig = kp.sign(&manifest.signing_message());
        let mut sig_bytes = [0u8; PACKAGE_SIGNATURE_BYTES];
        sig_bytes.copy_from_slice(sig.as_ref());
        let verified = assemble_verified(
            source,
            manifest_json.as_bytes(),
            spec.payload,
            sig_bytes,
            trust,
        )
        .expect("verified bundle");
        (
            verified.frame_bytes().to_vec(),
            verified.pack_sha256().clone(),
        )
    }

    #[derive(Clone)]
    struct StepSpec {
        request_id: u8,
        action: ManagerAction,
        expected_prev: Option<Sha256Hex>,
        proposed_next: Option<Sha256Hex>,
        expected_added_req: Vec<Capability>,
        expected_added_opt: Vec<Capability>,
        expected_state: Option<InstallState>,
        expected_version: Option<&'static str>,
    }

    /// Executes a single reviewed transition inside a forked child bound to a real PTY.
    fn run_pty_step(
        root: &Path,
        trust: TrustStore,
        source: SourceId,
        offer_frame: Option<Vec<u8>>,
        plugin_id: PluginId,
        step: StepSpec,
    ) -> i32 {
        let offers = match offer_frame {
            Some(frame) => OfferCatalog::from_signed_offers(&[(source, frame)], &trust).unwrap(),
            None => OfferCatalog::empty(),
        };

        // SAFETY: Valid POSIX PTY allocation calls with checked return values.
        let master_fd = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
        assert!(master_fd >= 0);
        let mut master = unsafe { fs::File::from_raw_fd(master_fd) };
        assert_eq!(unsafe { libc::grantpt(master_fd) }, 0);
        assert_eq!(unsafe { libc::unlockpt(master_fd) }, 0);
        let slave_name_ptr = unsafe { libc::ptsname(master_fd) };
        assert!(!slave_name_ptr.is_null());
        let slave_name = unsafe { CStr::from_ptr(slave_name_ptr) }.to_owned();

        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        // SAFETY: Short-lived child attaches stdio to the PTY slave, runs one
        // public PluginManager step, and terminates via `_exit`.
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

            let Ok((mut mgr, owner)) = PluginManager::open(root, trust, offers) else {
                unsafe { libc::_exit(10) };
            };
            let Ok(inv) = mgr.inventory(&owner) else {
                unsafe { libc::_exit(11) };
            };
            let Some(stamp) = inv.stamp else {
                unsafe { libc::_exit(12) };
            };
            let Ok(review) = mgr.stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: format!("{:032x}", step.request_id),
                    displayed_stamp: stamp,
                    action: step.action,
                    plugin_id,
                    expected_previous_pack_sha256: step.expected_prev,
                    proposed_next_pack_sha256: step.proposed_next,
                },
            ) else {
                unsafe { libc::_exit(13) };
            };
            if review.detail.capability_diff.added_required != step.expected_added_req {
                unsafe { libc::_exit(14) };
            }
            if review.detail.capability_diff.added_optional != step.expected_added_opt {
                unsafe { libc::_exit(15) };
            }
            let Ok(conf) = owner.confirm_on_terminal(&review) else {
                unsafe { libc::_exit(16) };
            };
            let Ok(receipt) = mgr.apply_reviewed(&owner, conf) else {
                unsafe { libc::_exit(17) };
            };
            if receipt.outcome != ApplyOutcome::Applied {
                unsafe { libc::_exit(18) };
            }
            match (
                &receipt.verified_after,
                step.expected_state,
                step.expected_version,
            ) {
                (Some(meta), Some(exp_state), Some(exp_ver)) => {
                    if meta.state != Some(exp_state) || meta.version.as_str() != exp_ver {
                        unsafe { libc::_exit(19) };
                    }
                }
                (None, None, None) => {}
                _ => unsafe { libc::_exit(20) },
            }
            unsafe { libc::_exit(0) };
        }

        let mut prompt_buf = Vec::new();
        let mut chunk = [0u8; 512];
        let marker = b"then Enter:";
        while !prompt_buf.windows(marker.len()).any(|w| w == marker) {
            let n = master.read(&mut chunk).unwrap();
            assert!(n > 0, "PTY closed before confirmation prompt");
            prompt_buf.extend_from_slice(&chunk[..n]);
        }
        let prompt_text = String::from_utf8_lossy(&prompt_buf);
        let sha = prompt_text
            .split("Type approve ")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .expect("review digest");
        assert_eq!(sha.len(), 64);

        master
            .write_all(format!("approve {sha}\n").as_bytes())
            .unwrap();
        master.flush().unwrap();

        let mut drained = Vec::new();
        let _ = master.read_to_end(&mut drained);
        drop(master);

        let mut status: libc::c_int = 0;
        let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
        assert_eq!(waited, pid);
        if libc::WIFEXITED(status) {
            libc::WEXITSTATUS(status)
        } else {
            -1
        }
    }

    #[test]
    fn signed_plugin_full_lifecycle_e2e() {
        let dir = ScratchDir::new("full");
        let (kp, pk) = keypair([0x61; 32]);
        let source = SourceId::parse("local_pixh").unwrap();
        let plugin_id_str = "pixh.plugin.e2e";
        let plugin_id = PluginId::parse(plugin_id_str).unwrap();
        let trust = TrustStore::new([TrustedSource::new(
            source.clone(),
            SignerId::parse("pixh_signer").unwrap(),
            pk,
            [plugin_id.clone()],
        )
        .unwrap()])
        .unwrap();

        let (v1_frame, v1_sha) = build_signed_bundle(
            &kp,
            &source,
            &BundleSpec {
                plugin_id: plugin_id_str,
                version: "1.0.0",
                required_caps: &["redact_context"],
                optional_caps: &[],
                payload: b"\0asm\x01\0\0\0v100",
            },
            &trust,
        );
        let (v1_1_frame, v1_1_sha) = build_signed_bundle(
            &kp,
            &source,
            &BundleSpec {
                plugin_id: plugin_id_str,
                version: "1.1.0",
                required_caps: &["format_tool_output", "redact_context"],
                optional_caps: &["propose_review_findings"],
                payload: b"\0asm\x01\0\0\0v110",
            },
            &trust,
        );

        // Tampered payload bytes must fail OfferCatalog signature/digest verification.
        let mut tampered_payload = v1_frame.clone();
        let last = tampered_payload.len() - 1;
        tampered_payload[last] ^= 0xff;
        assert_eq!(
            OfferCatalog::from_signed_offers(&[(source.clone(), tampered_payload)], &trust).err(),
            Some(ManagerError::Unverified)
        );

        // Untrusted signer key must fail OfferCatalog verification.
        let (rogue_kp, rogue_pk) = keypair([0x62; 32]);
        let rogue_trust = TrustStore::new([TrustedSource::new(
            source.clone(),
            SignerId::parse("pixh_signer").unwrap(),
            rogue_pk,
            [plugin_id.clone()],
        )
        .unwrap()])
        .unwrap();
        let (rogue_frame, _) = build_signed_bundle(
            &rogue_kp,
            &source,
            &BundleSpec {
                plugin_id: plugin_id_str,
                version: "1.2.0",
                required_caps: &["redact_context"],
                optional_caps: &[],
                payload: b"\0asm\x01\0\0\0rogue",
            },
            &rogue_trust,
        );
        assert_eq!(
            OfferCatalog::from_signed_offers(&[(source.clone(), rogue_frame)], &trust).err(),
            Some(ManagerError::Unverified)
        );

        // 1. Install v1.0.0 -> InstalledInactive with RedactContext diff.
        assert_eq!(
            run_pty_step(
                &dir.0,
                trust.clone(),
                source.clone(),
                Some(v1_frame.clone()),
                plugin_id.clone(),
                StepSpec {
                    request_id: 1,
                    action: ManagerAction::Install,
                    expected_prev: None,
                    proposed_next: Some(v1_sha.clone()),
                    expected_added_req: vec![Capability::RedactContext],
                    expected_added_opt: vec![],
                    expected_state: Some(InstallState::InstalledInactive),
                    expected_version: Some("1.0.0"),
                },
            ),
            0
        );

        // 2. Disable v1.0.0 -> Disabled.
        assert_eq!(
            run_pty_step(
                &dir.0,
                trust.clone(),
                source.clone(),
                None,
                plugin_id.clone(),
                StepSpec {
                    request_id: 2,
                    action: ManagerAction::Disable,
                    expected_prev: Some(v1_sha.clone()),
                    proposed_next: None,
                    expected_added_req: vec![],
                    expected_added_opt: vec![],
                    expected_state: Some(InstallState::Disabled),
                    expected_version: Some("1.0.0"),
                },
            ),
            0
        );

        // 3. ReopenInactive v1.0.0 -> InstalledInactive (management-only; no Activate API).
        assert_eq!(
            run_pty_step(
                &dir.0,
                trust.clone(),
                source.clone(),
                None,
                plugin_id.clone(),
                StepSpec {
                    request_id: 3,
                    action: ManagerAction::ReopenInactive,
                    expected_prev: Some(v1_sha.clone()),
                    proposed_next: None,
                    expected_added_req: vec![],
                    expected_added_opt: vec![],
                    expected_state: Some(InstallState::InstalledInactive),
                    expected_version: Some("1.0.0"),
                },
            ),
            0
        );

        // 4. Signed upgrade v1.0.0 -> v1.1.0 with capability diff check.
        assert_eq!(
            run_pty_step(
                &dir.0,
                trust.clone(),
                source.clone(),
                Some(v1_1_frame),
                plugin_id.clone(),
                StepSpec {
                    request_id: 4,
                    action: ManagerAction::Update,
                    expected_prev: Some(v1_sha.clone()),
                    proposed_next: Some(v1_1_sha.clone()),
                    expected_added_req: vec![Capability::FormatToolOutput],
                    expected_added_opt: vec![Capability::ProposeReviewFindings],
                    expected_state: Some(InstallState::InstalledInactive),
                    expected_version: Some("1.1.0"),
                },
            ),
            0
        );

        // 5. Downgrade v1.1.0 -> v1.0.0 via Update must be rejected as Conflict.
        {
            let offers =
                OfferCatalog::from_signed_offers(&[(source.clone(), v1_frame.clone())], &trust)
                    .unwrap();
            let (mut mgr, owner) = PluginManager::open(&dir.0, trust.clone(), offers).unwrap();
            let stamp = mgr.inventory(&owner).unwrap().stamp.unwrap();
            assert_eq!(
                mgr.stage_review(
                    &owner,
                    ReviewRequest {
                        scope: owner.scope().clone(),
                        request_id: format!("{:032x}", 5),
                        displayed_stamp: stamp,
                        action: ManagerAction::Update,
                        plugin_id: plugin_id.clone(),
                        expected_previous_pack_sha256: Some(v1_1_sha.clone()),
                        proposed_next_pack_sha256: Some(v1_sha.clone()),
                    },
                )
                .unwrap_err(),
                ManagerError::Conflict
            );
        }

        // 6. Explicit Rollback v1.1.0 -> v1.0.0 succeeds and preserves InstalledInactive.
        assert_eq!(
            run_pty_step(
                &dir.0,
                trust.clone(),
                source.clone(),
                None,
                plugin_id.clone(),
                StepSpec {
                    request_id: 6,
                    action: ManagerAction::Rollback,
                    expected_prev: Some(v1_1_sha),
                    proposed_next: Some(v1_sha.clone()),
                    expected_added_req: vec![],
                    expected_added_opt: vec![],
                    expected_state: Some(InstallState::InstalledInactive),
                    expected_version: Some("1.0.0"),
                },
            ),
            0
        );

        // 7. Remove (uninstall to tombstone) -> inventory becomes empty.
        assert_eq!(
            run_pty_step(
                &dir.0,
                trust.clone(),
                source.clone(),
                None,
                plugin_id.clone(),
                StepSpec {
                    request_id: 7,
                    action: ManagerAction::Remove,
                    expected_prev: Some(v1_sha.clone()),
                    proposed_next: None,
                    expected_added_req: vec![],
                    expected_added_opt: vec![],
                    expected_state: None,
                    expected_version: None,
                },
            ),
            0
        );

        // 8. Reinstall of removed v1.0.0 blocked by anti-rollback watermark.
        let offers = OfferCatalog::from_signed_offers(&[(source, v1_frame)], &trust).unwrap();
        let (mut mgr, owner) = PluginManager::open(&dir.0, trust, offers).unwrap();
        let inv = mgr.inventory(&owner).unwrap();
        assert!(inv.installed.is_empty());
        assert_eq!(
            mgr.stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: format!("{:032x}", 8),
                    displayed_stamp: inv.stamp.unwrap(),
                    action: ManagerAction::Install,
                    plugin_id,
                    expected_previous_pack_sha256: None,
                    proposed_next_pack_sha256: Some(v1_sha),
                },
            )
            .unwrap_err(),
            ManagerError::Conflict
        );
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn non_linux_lifecycle_reports_unsupported_platform() {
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
