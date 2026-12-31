use super::*;
use plugin_contract::{PluginId, PluginManifestV1, SignerId};
use plugin_package::{assemble_verified, TrustedSource, PACKAGE_SIGNATURE_BYTES};
use ring::signature::{Ed25519KeyPair, KeyPair};

const SEED_PRIMARY: [u8; 32] = [0x41; 32];
#[cfg(target_os = "linux")]
const SEED_WRONG: [u8; 32] = [0x42; 32];

fn keypair(seed: &[u8; 32]) -> (Ed25519KeyPair, [u8; 32]) {
    let kp = Ed25519KeyPair::from_seed_unchecked(seed).expect("deterministic test seed");
    let mut pk = [0u8; 32];
    pk.copy_from_slice(kp.public_key().as_ref());
    (kp, pk)
}

fn build_signed_wasm_frame(
    kp: &Ed25519KeyPair,
    source_id: &SourceId,
    version: &str,
    required_caps: &[&str],
    optional_caps: &[&str],
    payload: &[u8],
    trust: &TrustStore,
) -> (Vec<u8>, Sha256Hex) {
    let plugin_id = "pixh.plugin.redact";
    let req_json = required_caps
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(",");
    let opt_json = optional_caps
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(",");
    let mut entries: Vec<&str> = required_caps
        .iter()
        .chain(optional_caps.iter())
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
        plugin_id,
        version,
        payload.len(),
        sha256_hex(payload).as_str(),
        entry_json,
        req_json,
        opt_json,
        sha256_hex(b"synthetic-wasm-source").as_str()
    );
    let manifest = PluginManifestV1::decode_canonical(manifest_json.as_bytes()).expect("canonical");
    let sig = kp.sign(&manifest.signing_message());
    let mut sig_bytes = [0u8; PACKAGE_SIGNATURE_BYTES];
    sig_bytes.copy_from_slice(sig.as_ref());
    let verified = assemble_verified(
        source_id,
        manifest_json.as_bytes(),
        payload,
        sig_bytes,
        trust,
    )
    .expect("verified frame");
    (
        verified.frame_bytes().to_vec(),
        verified.pack_sha256().clone(),
    )
}

#[test]
fn parse_confirmation_line_requires_exact_digest() {
    let sha = "a".repeat(64);
    assert_eq!(
        parse_confirmation_line(&format!("approve {sha}\n"), &sha),
        Ok(true)
    );
    assert_eq!(
        parse_confirmation_line(&format!("cancel {sha}\r\n"), &sha),
        Ok(false)
    );
    assert_eq!(
        parse_confirmation_line(&format!("approve {}", "b".repeat(64)), &sha),
        Err(ManagerError::Conflict)
    );
    assert_eq!(
        parse_confirmation_line("yes", &sha),
        Err(ManagerError::Denied)
    );
}

#[test]
fn offer_catalog_verifies_signatures_and_rejects_duplicates() {
    let (kp, pk) = keypair(&SEED_PRIMARY);
    let source = SourceId::parse("local_pixh").unwrap();
    let plugin_id = PluginId::parse("pixh.plugin.redact").unwrap();
    let trust = TrustStore::new([TrustedSource::new(
        source.clone(),
        SignerId::parse("pixh_signer").unwrap(),
        pk,
        [plugin_id],
    )
    .unwrap()])
    .unwrap();
    let (frame, _) = build_signed_wasm_frame(
        &kp,
        &source,
        "1.0.0",
        &["redact_context"],
        &[],
        b"\0asm\x01\0\0\0",
        &trust,
    );
    let catalog =
        OfferCatalog::from_signed_offers(&[(source.clone(), frame.clone())], &trust).unwrap();
    assert_eq!(catalog.len(), 1);
    assert!(!catalog.is_empty());
    assert_eq!(
        OfferCatalog::from_signed_offers(
            &[(source.clone(), frame.clone()), (source, frame)],
            &trust
        )
        .err(),
        Some(ManagerError::Conflict)
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn open_returns_unsupported_platform_outside_linux() {
    let (_, pk) = keypair(&SEED_PRIMARY);
    let source = SourceId::parse("local_pixh").unwrap();
    let plugin_id = PluginId::parse("pixh.plugin.redact").unwrap();
    let trust = TrustStore::new([TrustedSource::new(
        source,
        SignerId::parse("pixh_signer").unwrap(),
        pk,
        [plugin_id],
    )
    .unwrap()])
    .unwrap();
    assert!(matches!(
        PluginManager::open(
            std::path::Path::new("must-not-open"),
            trust,
            OfferCatalog::empty()
        ),
        Err(ManagerError::UnsupportedPlatform)
    ));
}

#[cfg(target_os = "linux")]
mod linux_tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "pixh-pm-test-{label}-{}-{}",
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

    fn req_id(n: u8) -> String {
        format!("{n:032x}")
    }

    #[test]
    fn full_reviewed_lifecycle_with_capability_diff_rollback_and_tombstone() {
        let dir = ScratchDir::new("lifecycle");
        let (kp, pk) = keypair(&SEED_PRIMARY);
        let source = SourceId::parse("local_pixh").unwrap();
        let plugin_id = PluginId::parse("pixh.plugin.redact").unwrap();
        let trust = TrustStore::new([TrustedSource::new(
            source.clone(),
            SignerId::parse("pixh_signer").unwrap(),
            pk,
            [plugin_id.clone()],
        )
        .unwrap()])
        .unwrap();

        let (v1_frame, v1_sha) = build_signed_wasm_frame(
            &kp,
            &source,
            "1.0.0",
            &["redact_context"],
            &[],
            b"\0asm\x01\0\0\0v1",
            &trust,
        );
        let (v2_frame, v2_sha) = build_signed_wasm_frame(
            &kp,
            &source,
            "2.0.0",
            &["format_tool_output", "redact_context"],
            &["propose_review_findings"],
            b"\0asm\x01\0\0\0v2",
            &trust,
        );

        // 1. Install v1 (lands in InstalledInactive, never active).
        let (mut mgr, owner) = PluginManager::open(
            &dir.0,
            trust.clone(),
            OfferCatalog::from_signed_offers(&[(source.clone(), v1_frame.clone())], &trust)
                .unwrap(),
        )
        .unwrap();
        let inv0 = mgr.inventory(&owner).unwrap();
        assert!(inv0.management_only);
        assert_eq!(inv0.status, InventoryStatus::Ready);
        assert!(inv0.installed.is_empty());
        let s0 = inv0.stamp.unwrap();

        let rev_install = mgr
            .stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(1),
                    displayed_stamp: s0.clone(),
                    action: ManagerAction::Install,
                    plugin_id: plugin_id.clone(),
                    expected_previous_pack_sha256: None,
                    proposed_next_pack_sha256: Some(v1_sha.clone()),
                },
            )
            .unwrap();
        assert_eq!(
            rev_install.detail.capability_diff.added_required,
            vec![Capability::RedactContext]
        );
        let conf = owner.confirm_for_test(&rev_install, true).unwrap();
        let rec = mgr.apply_reviewed(&owner, conf).unwrap();
        assert_eq!(rec.outcome, ApplyOutcome::Applied);
        assert_eq!(
            rec.verified_after.as_ref().unwrap().state,
            Some(InstallState::InstalledInactive)
        );
        // Replaying request_id rejected.
        assert_eq!(
            mgr.stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(1),
                    displayed_stamp: rec.after_stamp.clone().unwrap(),
                    action: ManagerAction::Disable,
                    plugin_id: plugin_id.clone(),
                    expected_previous_pack_sha256: Some(v1_sha.clone()),
                    proposed_next_pack_sha256: None,
                },
            )
            .unwrap_err(),
            ManagerError::Conflict
        );
        drop(mgr);

        // 2. Update v1 -> v2 with CapabilityDiff verification.
        let (mut mgr, owner) = PluginManager::open(
            &dir.0,
            trust.clone(),
            OfferCatalog::from_signed_offers(&[(source.clone(), v2_frame)], &trust).unwrap(),
        )
        .unwrap();
        let s1 = mgr.inventory(&owner).unwrap().stamp.unwrap();
        let rev_update = mgr
            .stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(2),
                    displayed_stamp: s1,
                    action: ManagerAction::Update,
                    plugin_id: plugin_id.clone(),
                    expected_previous_pack_sha256: Some(v1_sha.clone()),
                    proposed_next_pack_sha256: Some(v2_sha.clone()),
                },
            )
            .unwrap();
        assert_eq!(
            rev_update.detail.capability_diff.added_required,
            vec![Capability::FormatToolOutput]
        );
        assert_eq!(
            rev_update.detail.capability_diff.added_optional,
            vec![Capability::ProposeReviewFindings]
        );
        let conf = owner.confirm_for_test(&rev_update, true).unwrap();
        let rec_u = mgr.apply_reviewed(&owner, conf).unwrap();
        assert_eq!(rec_u.outcome, ApplyOutcome::Applied);

        // 3. Disable v2 (metadata still inspected without payload exposure).
        let s2 = rec_u.after_stamp.unwrap();
        let rev_dis = mgr
            .stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(3),
                    displayed_stamp: s2,
                    action: ManagerAction::Disable,
                    plugin_id: plugin_id.clone(),
                    expected_previous_pack_sha256: Some(v2_sha.clone()),
                    proposed_next_pack_sha256: None,
                },
            )
            .unwrap();
        let rec_d = mgr
            .apply_reviewed(&owner, owner.confirm_for_test(&rev_dis, true).unwrap())
            .unwrap();
        assert_eq!(
            rec_d.verified_after.as_ref().unwrap().state,
            Some(InstallState::Disabled)
        );
        assert_eq!(mgr.inventory(&owner).unwrap().installed.len(), 1);

        // 4. Rollback v2 -> v1 while preserving Disabled state.
        let s3 = rec_d.after_stamp.unwrap();
        let rev_rb = mgr
            .stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(4),
                    displayed_stamp: s3,
                    action: ManagerAction::Rollback,
                    plugin_id: plugin_id.clone(),
                    expected_previous_pack_sha256: Some(v2_sha.clone()),
                    proposed_next_pack_sha256: Some(v1_sha.clone()),
                },
            )
            .unwrap();
        let rec_rb = mgr
            .apply_reviewed(&owner, owner.confirm_for_test(&rev_rb, true).unwrap())
            .unwrap();
        assert_eq!(
            rec_rb.verified_after.as_ref().unwrap().state,
            Some(InstallState::Disabled)
        );
        assert_eq!(
            rec_rb.verified_after.as_ref().unwrap().version.as_str(),
            "1.0.0"
        );

        // 5. ReopenInactive (still never active/enabled).
        let s4 = rec_rb.after_stamp.unwrap();
        let rev_reopen = mgr
            .stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(5),
                    displayed_stamp: s4,
                    action: ManagerAction::ReopenInactive,
                    plugin_id: plugin_id.clone(),
                    expected_previous_pack_sha256: Some(v1_sha.clone()),
                    proposed_next_pack_sha256: None,
                },
            )
            .unwrap();
        let rec_ro = mgr
            .apply_reviewed(&owner, owner.confirm_for_test(&rev_reopen, true).unwrap())
            .unwrap();
        assert_eq!(
            rec_ro.verified_after.as_ref().unwrap().state,
            Some(InstallState::InstalledInactive)
        );

        // 6. Remove -> tombstone omitted from inventory.
        let s5 = rec_ro.after_stamp.unwrap();
        let rev_rm = mgr
            .stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(6),
                    displayed_stamp: s5,
                    action: ManagerAction::Remove,
                    plugin_id: plugin_id.clone(),
                    expected_previous_pack_sha256: Some(v1_sha.clone()),
                    proposed_next_pack_sha256: None,
                },
            )
            .unwrap();
        let rec_rm = mgr
            .apply_reviewed(&owner, owner.confirm_for_test(&rev_rm, true).unwrap())
            .unwrap();
        assert_eq!(rec_rm.outcome, ApplyOutcome::Applied);
        assert!(rec_rm.verified_after.is_none());
        assert!(mgr.inventory(&owner).unwrap().installed.is_empty());
        drop(mgr);

        // Reinstall of downgraded v1 after tombstone is blocked by anti-rollback watermark.
        let (mut mgr, owner) = PluginManager::open(
            &dir.0,
            trust.clone(),
            OfferCatalog::from_signed_offers(&[(source, v1_frame)], &trust).unwrap(),
        )
        .unwrap();
        let s6 = mgr.inventory(&owner).unwrap().stamp.unwrap();
        assert_eq!(
            mgr.stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(7),
                    displayed_stamp: s6,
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

    #[test]
    fn rejects_denied_expired_revoked_tampered_and_flips_needs_recovery() {
        let dir = ScratchDir::new("negatives");
        let (kp, pk) = keypair(&SEED_PRIMARY);
        let source = SourceId::parse("local_pixh").unwrap();
        let plugin_id = PluginId::parse("pixh.plugin.redact").unwrap();
        let trust = TrustStore::new([TrustedSource::new(
            source.clone(),
            SignerId::parse("pixh_signer").unwrap(),
            pk,
            [plugin_id.clone()],
        )
        .unwrap()])
        .unwrap();
        let (v1_frame, v1_sha) = build_signed_wasm_frame(
            &kp,
            &source,
            "1.0.0",
            &["redact_context"],
            &[],
            b"\0asm\x01\0\0\0v1",
            &trust,
        );
        let (mut mgr, mut owner) = PluginManager::open(
            &dir.0,
            trust.clone(),
            OfferCatalog::from_signed_offers(&[(source.clone(), v1_frame)], &trust).unwrap(),
        )
        .unwrap();
        let s0 = mgr.inventory(&owner).unwrap().stamp.unwrap();

        // Denied confirmation performs zero writes.
        let r_deny = mgr
            .stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(10),
                    displayed_stamp: s0.clone(),
                    action: ManagerAction::Install,
                    plugin_id: plugin_id.clone(),
                    expected_previous_pack_sha256: None,
                    proposed_next_pack_sha256: Some(v1_sha.clone()),
                },
            )
            .unwrap();
        assert_eq!(
            mgr.apply_reviewed(&owner, owner.confirm_for_test(&r_deny, false).unwrap())
                .unwrap_err(),
            ManagerError::Denied
        );
        assert_eq!(mgr.inventory(&owner).unwrap().stamp.as_ref(), Some(&s0));

        // Expired confirmation rejected & consumed.
        let r_exp = mgr
            .stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(11),
                    displayed_stamp: s0.clone(),
                    action: ManagerAction::Install,
                    plugin_id: plugin_id.clone(),
                    expected_previous_pack_sha256: None,
                    proposed_next_pack_sha256: Some(v1_sha.clone()),
                },
            )
            .unwrap();
        let exp_conf = owner.confirm_for_test(&r_exp, true).unwrap();
        mgr.expire_pending_for_test();
        assert_eq!(
            mgr.apply_reviewed(&owner, exp_conf).unwrap_err(),
            ManagerError::Expired
        );

        // Tampered review digest rejected by confirm_for_test / verify_review.
        let mut r_tamper = mgr
            .stage_review(
                &owner,
                ReviewRequest {
                    scope: owner.scope().clone(),
                    request_id: req_id(12),
                    displayed_stamp: s0.clone(),
                    action: ManagerAction::Install,
                    plugin_id: plugin_id.clone(),
                    expected_previous_pack_sha256: None,
                    proposed_next_pack_sha256: Some(v1_sha.clone()),
                },
            )
            .unwrap();
        r_tamper.detail.ttl_ms = 1;
        assert_eq!(
            owner.confirm_for_test(&r_tamper, true).err(),
            Some(ManagerError::Conflict)
        );
        // Restore ttl_ms and actually install v1 for recovery/tamper tests.
        r_tamper.detail.ttl_ms = REVIEW_LIFETIME.as_millis() as u64;
        mgr.apply_reviewed(&owner, owner.confirm_for_test(&r_tamper, true).unwrap())
            .unwrap();

        // Revoked owner rejected.
        owner.revoke();
        assert_eq!(
            mgr.inventory(&owner).unwrap_err(),
            ManagerError::Unauthorized
        );
        drop(mgr);

        // Reopen with revoked/wrong trust -> inventory reports NeedsRecovery with empty rows.
        let (_, wrong_pk) = keypair(&SEED_WRONG);
        let wrong_trust = TrustStore::new([TrustedSource::new(
            source,
            SignerId::parse("pixh_signer").unwrap(),
            wrong_pk,
            [plugin_id],
        )
        .unwrap()])
        .unwrap();
        let (mgr_bad, owner_bad) =
            PluginManager::open(&dir.0, wrong_trust, OfferCatalog::empty()).unwrap();
        let inv_bad = mgr_bad.inventory(&owner_bad).unwrap();
        assert_eq!(inv_bad.status, InventoryStatus::NeedsRecovery);
        assert!(inv_bad.installed.is_empty());
        assert!(inv_bad.stamp.is_none());
    }
}
