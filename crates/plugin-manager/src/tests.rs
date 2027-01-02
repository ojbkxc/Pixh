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

    #[cfg(feature = "native-reviewed-management")]
    #[test]
    fn actual_native_session_trust_offer_review_lifecycle_and_reselect() {
        use crate::native_management::{
            NativeManagementRequest, NativeManagementSession, NativeOfferRequest,
            NativeOwnerDecision, NativeTrustReview,
        };
        use serde_json::{json, Value};
        let dir = ScratchDir::new("native-session");
        let (kp, pk) = keypair(&SEED_PRIMARY);
        let source = SourceId::parse("local_pixh").unwrap();
        let plugin = PluginId::parse("pixh.plugin.redact").unwrap();
        let key_hex = pk.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let descriptor = serde_json::to_vec(&json!({"schemaVersion":1,"sources":[{
            "sourceId":"local_pixh","signerId":"pixh_signer","publicKeyHex":key_hex,
            "pluginIds":["pixh.plugin.redact"]
        }]}))
        .unwrap();
        let review = || NativeTrustReview::from_selected_descriptor(&descriptor).unwrap();
        assert_eq!(review().sources()[0].signer_key_sha256, sha256_hex(&pk));
        assert!(matches!(
            NativeManagementSession::open_reviewed(&dir.0, review(), NativeOwnerDecision::Deny),
            Err(ManagerError::Denied)
        ));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
        let trust = TrustStore::new([TrustedSource::new(
            source.clone(),
            SignerId::parse("pixh_signer").unwrap(),
            pk,
            [plugin.clone()],
        )
        .unwrap()])
        .unwrap();
        let (v1, sha1) = build_signed_wasm_frame(
            &kp,
            &source,
            "1.0.0",
            &["redact_context"],
            &[],
            b"\0asm\x01\0\0\0v1",
            &trust,
        );
        let (v2, sha2) = build_signed_wasm_frame(
            &kp,
            &source,
            "2.0.0",
            &["format_tool_output", "redact_context"],
            &[],
            b"\0asm\x01\0\0\0v2",
            &trust,
        );
        // Trusted synthetic decisions test the core. The desktop alone
        // must supply a genuine OS modal and origin recheck.
        let mut session =
            NativeManagementSession::open_reviewed(&dir.0, review(), NativeOwnerDecision::Approve)
                .unwrap();
        let initial = session.inventory().unwrap();
        assert!(
            initial.management_only && initial.installed.is_empty() && initial.offers.is_empty()
        );
        let original_session = initial.session_id.clone();
        let offer_req = |session_id: &str| {
            NativeOfferRequest::decode(&json!({"sessionId":session_id,"sourceId":"local_pixh"}))
                .unwrap()
        };
        let mut tampered = v1.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(matches!(
            session.import_selected_offer(offer_req(&original_session), &tampered),
            Err(ManagerError::Unverified)
        ));
        let imported = session
            .import_selected_offer(offer_req(&original_session), &v1)
            .unwrap();
        assert_eq!(imported.offers[0].pack_sha256, sha1);
        assert_eq!(imported.stamp, initial.stamp);
        let req = |inv: &crate::native_management::NativeInventory,
                   n: u8,
                   action: &str,
                   prev: Option<&Sha256Hex>,
                   next: Option<&Sha256Hex>| {
            let stamp = inv.stamp.as_ref().unwrap();
            json!({"sessionId":inv.session_id,"requestId":req_id(n),"revision":stamp.revision,"stateSha256":stamp.state_sha256,
                "action":action,"pluginId":plugin,"expectedPreviousPackSha256":prev,"proposedNextPackSha256":next})
        };
        let decode = |v: &Value| NativeManagementRequest::decode(v).unwrap();
        let mut malformed = req(&imported, 1, "install", None, Some(&sha1));
        malformed
            .as_object_mut()
            .unwrap()
            .insert("approved".into(), Value::Bool(true));
        assert!(NativeManagementRequest::decode(&malformed).is_err());
        let mut malformed = req(&imported, 1, "install", None, Some(&sha1));
        malformed
            .as_object_mut()
            .unwrap()
            .remove("expectedPreviousPackSha256");
        assert!(NativeManagementRequest::decode(&malformed).is_err());
        let mut malformed = req(&imported, 1, "install", None, Some(&sha1));
        malformed["revision"] = json!(0);
        assert!(NativeManagementRequest::decode(&malformed).is_err());

        let denied = session
            .stage(decode(&req(&imported, 1, "install", None, Some(&sha1))))
            .unwrap();
        assert_eq!(
            denied.view().detail.capability_diff.added_required,
            vec![Capability::RedactContext]
        );
        assert!(matches!(
            session.finish_reviewed(denied, NativeOwnerDecision::Deny),
            Err(ManagerError::Denied)
        ));
        assert!(session.inventory().unwrap().installed.is_empty());
        assert_eq!(session.inventory().unwrap().stamp, imported.stamp);
        assert!(matches!(
            session.stage(decode(&req(&imported, 1, "install", None, Some(&sha1)))),
            Err(ManagerError::Conflict)
        ));
        let staged = session
            .stage(decode(&req(&imported, 2, "install", None, Some(&sha1))))
            .unwrap();
        assert!(matches!(
            session.import_selected_offer(offer_req(&original_session), &v2),
            Err(ManagerError::Busy)
        ));
        let installed = session
            .finish_reviewed(staged, NativeOwnerDecision::Approve)
            .unwrap();
        assert_eq!(installed.outcome, ApplyOutcome::Applied);
        assert_eq!(
            installed.verified_after.unwrap().state,
            Some(InstallState::InstalledInactive)
        );

        let snapshot = session.inventory().unwrap();
        let tamper_review = req(&snapshot, 90, "disable", Some(&sha1), None);
        let staged = session.stage(decode(&tamper_review)).unwrap();
        let object = dir.0.join(format!("pack-{}.piwp", sha1.as_str()));
        let original = fs::read(&object).unwrap();
        let mut altered = original.clone();
        let last = altered.len() - 1;
        altered[last] ^= 1;
        fs::write(&object, altered).unwrap();
        assert!(matches!(
            session.finish_reviewed(staged, NativeOwnerDecision::Approve),
            Err(ManagerError::RecoveryRequired)
        ));
        assert_eq!(
            session.inventory().unwrap().status,
            InventoryStatus::NeedsRecovery
        );
        // Test-only restoration of the exact bytes verifies that no catalog
        // transition or approval replay occurred despite the affirmative input.
        fs::write(&object, original).unwrap();
        assert_eq!(session.inventory().unwrap().stamp, snapshot.stamp);
        assert!(matches!(
            session.stage(decode(&tamper_review)),
            Err(ManagerError::Conflict)
        ));
        let staged = session
            .stage(decode(&req(&snapshot, 3, "disable", Some(&sha1), None)))
            .unwrap();
        let disabled = session
            .finish_reviewed(staged, NativeOwnerDecision::Approve)
            .unwrap();
        assert_eq!(
            disabled.verified_after.unwrap().state,
            Some(InstallState::Disabled)
        );
        let snapshot = session.inventory().unwrap();
        let staged = session
            .stage(decode(&req(
                &snapshot,
                4,
                "reopen_inactive",
                Some(&sha1),
                None,
            )))
            .unwrap();
        assert_eq!(
            session
                .finish_reviewed(staged, NativeOwnerDecision::Approve)
                .unwrap()
                .verified_after
                .unwrap()
                .state,
            Some(InstallState::InstalledInactive)
        );
        let snapshot = session
            .import_selected_offer(offer_req(&original_session), &v2)
            .unwrap();
        let staged = session
            .stage(decode(&req(
                &snapshot,
                5,
                "update",
                Some(&sha1),
                Some(&sha2),
            )))
            .unwrap();
        assert_eq!(
            staged.view().detail.capability_diff.added_required,
            vec![Capability::FormatToolOutput]
        );
        let updated = session
            .finish_reviewed(staged, NativeOwnerDecision::Approve)
            .unwrap();
        assert_eq!(updated.verified_after.unwrap().pack_sha256, sha2);
        let updated_inventory = session.inventory().unwrap();
        assert_eq!(updated_inventory.rollback_candidates.len(), 1);
        assert_eq!(updated_inventory.rollback_candidates[0].pack_sha256, sha1);
        assert_eq!(updated_inventory.rollback_candidates[0].plugin_id, plugin);
        assert_eq!(
            updated_inventory.rollback_candidates[0].version.as_str(),
            "1.0.0"
        );
        assert_eq!(
            updated_inventory.rollback_candidates[0].state,
            Some(InstallState::InstalledInactive)
        );
        let rollback_object = dir.0.join(format!("pack-{}.piwp", sha1.as_str()));
        let original_rollback = fs::read(&rollback_object).unwrap();
        let mut tampered_rollback = original_rollback.clone();
        let last = tampered_rollback.len() - 1;
        tampered_rollback[last] ^= 1;
        fs::write(&rollback_object, tampered_rollback).unwrap();
        let recovery = session.inventory().unwrap();
        assert_eq!(recovery.status, InventoryStatus::NeedsRecovery);
        assert!(recovery.stamp.is_none());
        assert!(
            recovery.rollback_candidates.is_empty()
                && recovery.installed.is_empty()
                && recovery.offers.is_empty()
        );
        assert!(matches!(
            session.stage(decode(&req(
                &updated_inventory,
                91,
                "disable",
                Some(&sha2),
                None
            ))),
            Err(ManagerError::RecoveryRequired)
        ));
        // Restore only our own synthetic fixture bytes; the actual catalog
        // never changed and no other lifecycle operation was authorized.
        fs::write(&rollback_object, original_rollback).unwrap();
        assert_eq!(session.inventory().unwrap(), updated_inventory);
        let old_request = req(&updated_inventory, 6, "rollback", Some(&sha2), Some(&sha1));
        session.revoke();
        assert!(matches!(
            session.inventory(),
            Err(ManagerError::Unauthorized)
        ));
        drop(session);
        // A different explicitly reviewed key cannot make installed bytes
        // trusted, even with a previously known exact catalog stamp.
        let (_, wrong_pk) = keypair(&SEED_WRONG);
        let wrong_descriptor = serde_json::to_vec(&json!({"schemaVersion":1,"sources":[{
            "sourceId":"local_pixh","signerId":"pixh_signer",
            "publicKeyHex":wrong_pk.iter().map(|x|format!("{x:02x}")).collect::<String>(),
            "pluginIds":["pixh.plugin.redact"]
        }]}))
        .unwrap();
        let mut wrong = NativeManagementSession::open_reviewed(
            &dir.0,
            NativeTrustReview::from_selected_descriptor(&wrong_descriptor).unwrap(),
            NativeOwnerDecision::Approve,
        )
        .unwrap();
        assert_eq!(
            wrong.inventory().unwrap().status,
            InventoryStatus::NeedsRecovery
        );
        let mut forged = old_request.clone();
        forged["sessionId"] = json!(wrong.session_id());
        assert!(matches!(
            wrong.stage(decode(&forged)),
            Err(ManagerError::RecoveryRequired)
        ));
        let wrong_session = wrong.session_id().to_owned();
        assert!(matches!(
            wrong.import_selected_offer(offer_req(&wrong_session), &v1),
            Err(ManagerError::RecoveryRequired)
        ));
        drop(wrong);
        // Trust does not silently survive: explicitly reselect/review.
        let mut session =
            NativeManagementSession::open_reviewed(&dir.0, review(), NativeOwnerDecision::Approve)
                .unwrap();
        let snapshot = session.inventory().unwrap();
        assert_ne!(snapshot.session_id, original_session);
        assert_eq!(snapshot.installed[0].pack_sha256, sha2);
        assert!(snapshot.offers.is_empty());
        assert_eq!(snapshot.rollback_candidates.len(), 1);
        assert_eq!(snapshot.rollback_candidates[0].pack_sha256, sha1);
        assert!(matches!(
            session.stage(decode(&old_request)),
            Err(ManagerError::Conflict)
        ));
        let rollback = session
            .stage(decode(&req(
                &snapshot,
                7,
                "rollback",
                Some(&sha2),
                Some(&sha1),
            )))
            .unwrap();
        assert_eq!(
            session
                .finish_reviewed(rollback, NativeOwnerDecision::Approve)
                .unwrap()
                .verified_after
                .unwrap()
                .pack_sha256,
            sha1
        );
        let snapshot = session.inventory().unwrap();
        let remove = session
            .stage(decode(&req(&snapshot, 8, "remove", Some(&sha1), None)))
            .unwrap();
        assert_eq!(
            session
                .finish_reviewed(remove, NativeOwnerDecision::Approve)
                .unwrap()
                .outcome,
            ApplyOutcome::Applied
        );
        assert!(session.inventory().unwrap().installed.is_empty());
        let current_session = session.session_id().to_owned();
        let snapshot = session
            .import_selected_offer(offer_req(&current_session), &v1)
            .unwrap();
        assert!(matches!(
            session.stage(decode(&req(&snapshot, 9, "install", None, Some(&sha1)))),
            Err(ManagerError::Conflict)
        ));
    }
}
