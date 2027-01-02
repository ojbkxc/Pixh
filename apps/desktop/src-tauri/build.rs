fn main() {
    let smoke = std::env::var_os("CARGO_FEATURE_NATIVE_SMOKE").is_some();
    let transcript_smoke = std::env::var_os("CARGO_FEATURE_NATIVE_TRANSCRIPT_SMOKE").is_some();
    let runtime_smoke = std::env::var_os("CARGO_FEATURE_NATIVE_RUNTIME_SMOKE").is_some();
    let team_webview_smoke = std::env::var_os("CARGO_FEATURE_NATIVE_TEAM_WEBVIEW_SMOKE").is_some();
    let model_runtime = std::env::var_os("CARGO_FEATURE_NATIVE_MODEL_RUNTIME").is_some();
    let overlay = std::env::var("TAURI_CONFIG").unwrap_or_default();
    if model_runtime {
        assert!(
            !smoke
                && !transcript_smoke
                && !runtime_smoke
                && !team_webview_smoke
                && std::env::var_os("CARGO_FEATURE_NATIVE_TEAM_CATALOG_SMOKE").is_none(),
            "native-model-runtime must not be combined with private smoke features"
        );
        assert_eq!(
            overlay.trim(),
            include_str!("tauri.model-runtime-overlay.json").trim(),
            "native-model-runtime requires the exact product feature overlay"
        );
    } else {
        assert!(
            !overlay.contains("pixh-model"),
            "model runtime capability requires native-model-runtime"
        );
    }
    if team_webview_smoke {
        assert!(
            !smoke && !transcript_smoke && !runtime_smoke,
            "team WebView smoke must be an exclusive feature"
        );
        assert_eq!(
            overlay.trim(),
            include_str!("tauri.team-catalog-smoke-overlay.json").trim(),
            "native-team-webview-smoke requires the exact private configuration overlay"
        );
    } else if runtime_smoke {
        assert!(
            !smoke && !transcript_smoke,
            "runtime smoke must be an exclusive feature"
        );
        assert_eq!(
            overlay.trim(),
            include_str!("tauri.runtime-smoke-overlay.json").trim(),
            "native-runtime-smoke requires the exact private configuration overlay"
        );
    } else if transcript_smoke {
        assert!(smoke, "transcript smoke requires native-smoke");
        assert_eq!(
            overlay.trim(),
            include_str!("tauri.transcript-smoke-overlay.json").trim(),
            "native-transcript-smoke requires the exact private configuration overlay"
        );
    } else if smoke {
        assert_eq!(
            overlay.trim(),
            include_str!("tauri.smoke-overlay.json").trim(),
            "native-smoke requires the exact private configuration overlay"
        );
    } else {
        assert!(
            !overlay.contains("pixh-native-smoke")
                && !overlay.contains("com.ojbkxc.pixh.native-smoke")
                && !overlay.contains("com.ojbkxc.pixh.transcript-smoke")
                && !overlay.contains("com.ojbkxc.pixh.runtime-smoke")
                && !overlay.contains("pixh-runtime-smoke")
                && !overlay.contains("com.ojbkxc.pixh.team-catalog-smoke")
                && !overlay.contains("pixh-team-catalog-smoke"),
            "smoke overlay is invalid without the native-smoke feature"
        );
    }
    println!("cargo:rerun-if-changed=tauri.model-runtime-overlay.json");
    println!("cargo:rerun-if-changed=tauri.smoke-overlay.json");
    println!("cargo:rerun-if-changed=tauri.transcript-smoke-overlay.json");
    println!("cargo:rerun-if-changed=tauri.runtime-smoke-overlay.json");
    println!("cargo:rerun-if-changed=tauri.team-catalog-smoke-overlay.json");
    let commands: &'static [&'static str] = if model_runtime {
        &[
            "get_snapshot",
            "queue_run",
            "request_cancel",
            "create_workspace",
            "select_workspace",
            "read_transcript",
            "append_user_message",
            "get_provider_profiles",
            "get_purge_settings",
            "set_purge_settings",
            "preview_purge_settings",
            "enable_model_runtime",
            "create_provider_profile",
            "activate_provider_profile",
            "send_model_message",
            "read_model_run_status",
            "cancel_model_run",
            "prior_model_recovery_candidates",
            "close_prior_model_run",
        ]
    } else if team_webview_smoke {
        &[
            "get_snapshot",
            "get_team_catalog_capabilities",
            "read_team_catalog",
            "edit_team_catalog",
            "team_catalog_smoke_diagnostic",
            "team_catalog_smoke_finish",
        ]
    } else if runtime_smoke {
        &[
            "runtime_smoke_status",
            "runtime_smoke_send",
            "runtime_smoke_cancel",
            "runtime_smoke_diagnostic",
            "runtime_smoke_finish",
        ]
    } else if transcript_smoke {
        &[
            "get_snapshot",
            "queue_run",
            "request_cancel",
            "create_workspace",
            "select_workspace",
            "read_transcript",
            "append_user_message",
            "report_native_smoke",
        ]
    } else if smoke {
        &[
            "get_snapshot",
            "queue_run",
            "request_cancel",
            "create_workspace",
            "select_workspace",
            "report_native_smoke",
        ]
    } else {
        &[
            "get_snapshot",
            "queue_run",
            "request_cancel",
            "create_workspace",
            "select_workspace",
            "read_transcript",
            "append_user_message",
        ]
    };
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(commands)),
    )
    .expect("PIXH native configuration invalid");

    // Tauri's pinned tauri-winres/embed-resource stack attaches its generated
    // resource (including Common Controls v6 activation context) to bin
    // targets only. The feature-only integration test links native GUI code
    // too; reuse that exact resource instead of synthesizing a second manifest.
    if cfg!(all(windows, target_env = "msvc"))
        && std::env::var_os("CARGO_FEATURE_NATIVE_OS_CONSENT").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").ok().as_deref() == Some("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").ok().as_deref() == Some("msvc")
    {
        let resource = std::path::PathBuf::from(
            std::env::var_os("OUT_DIR").expect("PIXH consent test build output unavailable"),
        )
        .join("resource.lib");
        assert!(
            resource.is_absolute() && resource.is_file(),
            "PIXH consent test native resource unavailable"
        );
        println!("cargo:rustc-link-arg-tests={}", resource.display());
    }
}
