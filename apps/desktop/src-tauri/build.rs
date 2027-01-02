mod workspace_feature_policy;

fn main() {
    let smoke = std::env::var_os("CARGO_FEATURE_NATIVE_SMOKE").is_some();
    let transcript_smoke = std::env::var_os("CARGO_FEATURE_NATIVE_TRANSCRIPT_SMOKE").is_some();
    let runtime_smoke = std::env::var_os("CARGO_FEATURE_NATIVE_RUNTIME_SMOKE").is_some();
    let team_webview_smoke = std::env::var_os("CARGO_FEATURE_NATIVE_TEAM_WEBVIEW_SMOKE").is_some();
    let model_runtime = std::env::var_os("CARGO_FEATURE_NATIVE_MODEL_RUNTIME").is_some();
    let anthropic_runtime =
        std::env::var_os("CARGO_FEATURE_NATIVE_ANTHROPIC_MODEL_RUNTIME").is_some();
    let workspace_combined = std::env::var_os("CARGO_FEATURE_NATIVE_WORKSPACE_COMBINED").is_some();
    let workspace_linux = std::env::var_os("CARGO_FEATURE_NATIVE_WORKSPACE_LINUX").is_some();
    let workspace_windows = std::env::var_os("CARGO_FEATURE_NATIVE_WORKSPACE_WINDOWS").is_some();
    let workspace_macos = std::env::var_os("CARGO_FEATURE_NATIVE_WORKSPACE_MACOS").is_some();
    let model_discovery = std::env::var_os("CARGO_FEATURE_NATIVE_MODEL_DISCOVERY").is_some();
    let lsp_reviewed = std::env::var_os("CARGO_FEATURE_NATIVE_LSP_REVIEWED_HOST").is_some();
    let plugin_management = std::env::var_os("CARGO_FEATURE_NATIVE_PLUGIN_MANAGEMENT").is_some();
    let team_wave_product = std::env::var_os("CARGO_FEATURE_NATIVE_TEAM_WAVE_PRODUCT").is_some();
    let quit_rehearsal = std::env::var_os("CARGO_FEATURE_NATIVE_MACOS_QUIT_REHEARSAL").is_some();
    let team_product = std::env::var_os("CARGO_FEATURE_NATIVE_TEAM_PRODUCT").is_some();
    let team_execution_product =
        std::env::var_os("CARGO_FEATURE_NATIVE_TEAM_EXECUTION_PRODUCT").is_some();
    let linux_project = std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_PRODUCT").is_some();
    let windows_project =
        std::env::var_os("CARGO_FEATURE_NATIVE_WINDOWS_PROJECT_PRODUCT").is_some();
    let project_product = linux_project || windows_project;
    let project_worker = std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_WORKER_PRODUCT").is_some();
    assert!(
        !anthropic_runtime
            || (model_runtime
                && !workspace_combined
                && !model_discovery
                && !team_product
                && !team_execution_product
                && !team_wave_product
                && !project_product
                && !project_worker
                && !lsp_reviewed
                && !plugin_management
                && !smoke
                && !transcript_smoke
                && !runtime_smoke
                && !team_webview_smoke
                && !quit_rehearsal),
        "explicit Anthropic v8 model-only candidate is incompatible with other native owners"
    );
    assert!(
        !project_worker || linux_project,
        "C5 native worker requires the explicit Linux project product"
    );
    let mac_metadata = std::env::var_os("CARGO_FEATURE_NATIVE_MACOS_PROJECT_METADATA").is_some();
    assert!(
        !mac_metadata
            || (!project_product
                && team_execution_product
                && std::env::var("CARGO_CFG_TARGET_OS").ok().as_deref() == Some("macos")
                && std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_GRANT_REHEARSAL").is_none()),
        "Mac metadata product requires its exclusive macOS native team execution setup"
    );
    let project_rehearsal =
        std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_GRANT_REHEARSAL").is_some();
    assert!(
        !project_product || !project_rehearsal,
        "native project fixture and product are exclusive"
    );
    let target = std::env::var("CARGO_CFG_TARGET_OS").ok();
    // The combined marker is only meaningful with one exact platform feature.
    // No storage schema or project-tool mode is selected by this compile gate.
    workspace_feature_policy::WorkspaceFeatures {
        marker: workspace_combined,
        linux: workspace_linux,
        windows: workspace_windows,
        macos: workspace_macos,
        model_runtime,
        discovery: model_discovery,
        team: team_product,
        execution: team_execution_product,
        wave: team_wave_product,
        linux_project,
        windows_project,
        mac_metadata,
        plugin: plugin_management,
        windows_chooser: std::env::var_os("CARGO_FEATURE_NATIVE_WINDOWS_PROJECT_CHOOSER_REHEARSAL")
            .is_some(),
        mac_chooser: std::env::var_os("CARGO_FEATURE_NATIVE_MACOS_PROJECT_CHOOSER_REHEARSAL")
            .is_some(),
        incompatible: project_rehearsal
            || quit_rehearsal
            || smoke
            || transcript_smoke
            || runtime_smoke
            || team_webview_smoke
            || std::env::var_os("CARGO_FEATURE_NATIVE_TEAM_CATALOG_SMOKE").is_some()
            || std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_STORAGE_MIGRATION").is_some()
            || std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_LOCAL_PRODUCT").is_some()
            || std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_WORKER_PRODUCT").is_some()
            || std::env::var_os("CARGO_FEATURE_NATIVE_LSP_REVIEWED_HOST").is_some()
            || std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_LOCAL_TOOL_BOUNDARY").is_some()
            || std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_LIVE_GRANT_OBSERVATION").is_some()
            || std::env::var_os("CARGO_FEATURE_NATIVE_COMPATIBLE_V7_STARTUP").is_some()
            || std::env::var_os("CARGO_FEATURE_NATIVE_COMPATIBLE_V7_PROJECT_STARTUP").is_some(),
    }
    .validate(target.as_deref().unwrap_or(""))
    .expect("invalid combined workspace feature composition");
    assert!(
        !linux_project || !windows_project,
        "native project platform features are exclusive"
    );
    assert!(
        !linux_project || (team_execution_product && target.as_deref() == Some("linux")),
        "native-project-product is Linux-only and requires team execution product"
    );
    assert!(
        !windows_project || (team_execution_product && target.as_deref() == Some("windows")),
        "native-windows-project-product is Windows-only and requires team execution product"
    );
    assert!(
        !team_execution_product || team_product,
        "native-team-execution-product requires native-team-product"
    );
    assert!(
        !team_product || model_runtime,
        "native-team-product requires native-model-runtime"
    );
    assert!(
        !quit_rehearsal
            || (model_runtime
                && !team_product
                && !team_execution_product
                && !project_product
                && !mac_metadata
                && !project_rehearsal
                && std::env::var("CARGO_CFG_TARGET_OS").ok().as_deref() == Some("macos")),
        "private Mac Quit rehearsal requires native-model-runtime only on macOS"
    );
    assert!(
        !model_discovery
            || workspace_combined
            || (model_runtime
                && !team_product
                && !team_execution_product
                && !project_product
                && !project_rehearsal
                && !quit_rehearsal
                && !mac_metadata
                && !plugin_management
                && !team_wave_product),
        "native model discovery requires its isolated model-only configuration"
    );
    assert!(
        !plugin_management
            || workspace_combined
            || (model_runtime
                && !team_product
                && !team_execution_product
                && !project_product
                && !quit_rehearsal
                && !project_rehearsal
                && !mac_metadata
                && !model_discovery
                && !team_wave_product
                && std::env::var("CARGO_CFG_TARGET_OS").ok().as_deref() == Some("linux")),
        "native-plugin-management is a Linux model-only candidate with exact separate overlay"
    );
    assert!(
        !team_wave_product
            || workspace_combined
            || (team_execution_product
                && !project_product
                && !mac_metadata
                && !quit_rehearsal
                && !project_rehearsal
                && !model_discovery
                && !plugin_management
                && std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_STORAGE_MIGRATION").is_none()),
        "native team wave requires its exclusive team execution overlay"
    );
    assert!(
        std::env::var_os("CARGO_FEATURE_NATIVE_COMPATIBLE_V7_STARTUP").is_none()
            || (team_execution_product
                && std::env::var("CARGO_CFG_TARGET_OS").ok().as_deref() == Some("linux")),
        "explicit v7 native startup is Linux-only and requires the team execution owner"
    );
    assert!(
        !lsp_reviewed
            || (model_runtime
                && !workspace_combined
                && !workspace_linux
                && !workspace_windows
                && !workspace_macos
                && !project_worker
                && !model_discovery
                && !plugin_management
                && !team_product
                && !team_execution_product
                && !team_wave_product
                && !project_product
                && !project_rehearsal
                && !mac_metadata
                && !quit_rehearsal
                && std::env::var_os("CARGO_FEATURE_NATIVE_WINDOWS_PROJECT_CHOOSER_REHEARSAL")
                    .is_none()
                && std::env::var_os("CARGO_FEATURE_NATIVE_MACOS_PROJECT_CHOOSER_REHEARSAL")
                    .is_none()
                && std::env::var_os("CARGO_FEATURE_NATIVE_COMPATIBLE_V7_STARTUP").is_none()
                && std::env::var_os("CARGO_FEATURE_NATIVE_COMPATIBLE_V7_PROJECT_STARTUP")
                    .is_none()
                && std::env::var_os("CARGO_FEATURE_NATIVE_PROJECT_STORAGE_MIGRATION").is_none()
                && target.as_deref() == Some("linux")),
        "native-lsp-reviewed-host requires its exclusive Linux model-only configuration"
    );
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
        let expected_overlay = if workspace_linux {
            include_str!("tauri.workspace-linux-overlay.json")
        } else if workspace_windows {
            include_str!("tauri.workspace-windows-overlay.json")
        } else if workspace_macos {
            include_str!("tauri.workspace-macos-overlay.json")
        } else if anthropic_runtime {
            include_str!("tauri.model-protocol-overlay.json")
        } else if model_discovery {
            include_str!("tauri.model-discovery-overlay.json")
        } else if plugin_management {
            include_str!("tauri.plugin-management-overlay.json")
        } else if lsp_reviewed {
            include_str!("tauri.lsp-reviewed-host-overlay.json")
        } else if quit_rehearsal {
            include_str!("tauri.macos-quit-rehearsal-overlay.json")
        } else if project_worker {
            include_str!("tauri.project-worker-product-overlay.json")
        } else if project_product {
            include_str!("tauri.project-product-overlay.json")
        } else if mac_metadata {
            include_str!("tauri.macos-project-metadata-overlay.json")
        } else if team_wave_product {
            include_str!("tauri.team-wave-product-overlay.json")
        } else if team_execution_product {
            include_str!("tauri.team-execution-product-overlay.json")
        } else if team_product {
            include_str!("tauri.team-product-overlay.json")
        } else {
            include_str!("tauri.model-runtime-overlay.json")
        };
        assert_eq!(
            overlay.trim(),
            expected_overlay.trim(),
            "native model/team product requires its exact feature overlay"
        );
    } else {
        assert!(
            !overlay.contains("pixh-model")
                && !overlay.contains("pixh-team-product")
                && !overlay.contains("pixh-team-execution-product")
                && !overlay.contains("pixh-team-wave-product")
                && !overlay.contains("pixh-project-product")
                && !overlay.contains("pixh-project-worker-product")
                && !overlay.contains("pixh-macos-project-metadata")
                && !overlay.contains("pixh-plugin-management")
                && !overlay.contains("pixh-lsp-reviewed-host")
                && !overlay.contains("pixh-model-discovery")
                && !overlay.contains("pixh-macos-quit-rehearsal")
                && !overlay.contains("com.ojbkxc.pixh.macos-quit-rehearsal"),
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
    println!("cargo:rerun-if-changed=tauri.macos-quit-rehearsal-overlay.json");
    println!("cargo:rerun-if-changed=tauri.model-runtime-overlay.json");
    println!("cargo:rerun-if-changed=workspace_feature_policy.rs");
    println!("cargo:rerun-if-changed=tauri.workspace-linux-overlay.json");
    println!("cargo:rerun-if-changed=tauri.workspace-windows-overlay.json");
    println!("cargo:rerun-if-changed=tauri.workspace-macos-overlay.json");
    println!("cargo:rerun-if-changed=tauri.model-discovery-overlay.json");
    println!("cargo:rerun-if-changed=tauri.plugin-management-overlay.json");
    println!("cargo:rerun-if-changed=tauri.team-product-overlay.json");
    println!("cargo:rerun-if-changed=tauri.team-execution-product-overlay.json");
    println!("cargo:rerun-if-changed=tauri.team-wave-product-overlay.json");
    println!("cargo:rerun-if-changed=tauri.project-product-overlay.json");
    println!("cargo:rerun-if-changed=tauri.project-worker-product-overlay.json");
    println!("cargo:rerun-if-changed=tauri.macos-project-metadata-overlay.json");
    println!("cargo:rerun-if-changed=tauri.smoke-overlay.json");
    println!("cargo:rerun-if-changed=tauri.transcript-smoke-overlay.json");
    println!("cargo:rerun-if-changed=tauri.runtime-smoke-overlay.json");
    println!("cargo:rerun-if-changed=tauri.team-catalog-smoke-overlay.json");
    macro_rules! model_manifest_commands {
        ($($extra:literal),*) => {
            &[
            "get_snapshot",
            "queue_run",
            "request_cancel",
            "create_workspace",
            "select_workspace",
            "read_transcript",
            "append_user_message",
            "read_transcript_window",
            "get_provider_profiles",
            "pi_session_request",
            "list_provider_models",
            "get_purge_settings",
            "set_purge_settings",
            "preview_purge_settings",
            "enable_model_runtime",
            "create_provider_profile",
            "activate_provider_profile",
            "forget_provider_credential",
            "set_provider_profile_state",
            "send_model_message",
            "read_model_run_status",
            "cancel_model_run",
            "prior_model_recovery_candidates",
            "close_prior_model_run", $($extra),*]
        };
    }
    macro_rules! team_manifest_commands {
        ($($extra:literal),*) => {
            model_manifest_commands!(
                "get_team_catalog_setup",
                "enable_team_catalog",
                "get_team_catalog_capabilities",
                "read_team_catalog",
                "edit_team_catalog" $(,$extra)*
            )
        };
    }
    macro_rules! execution_manifest_commands {
        ($($extra:literal),*) => {
            team_manifest_commands!(
                "get_team_execution_setup",
                "enable_team_execution_setup",
                "read_team_member_profiles",
                "bind_team_member_profile",
                "send_team_task",
                "read_team_execution",
                "cancel_team_task",
                "review_team_result",
                "prior_team_candidates",
                "reconcile_prior_team" $(,$extra)*
            )
        };
    }
    macro_rules! workspace_manifest_commands {
        ($($extra:literal),*) => {
            execution_manifest_commands!(
                "discover_provider_models",
                "send_team_wave",
                "read_team_wave" $(,$extra)*
            )
        };
    }
    let commands: &'static [&'static str] = if model_runtime {
        if workspace_linux {
            workspace_manifest_commands!(
                "get_plugin_inventory",
                "open_plugin_management",
                "import_plugin_offer",
                "review_plugin_change",
                "close_plugin_management",
                "choose_project_root",
                "get_project_grant",
                "list_project_directory",
                "read_project_text",
                "revoke_project_grant"
            )
        } else if workspace_windows {
            workspace_manifest_commands!(
                "choose_project_root",
                "get_project_grant",
                "list_project_directory",
                "read_project_text",
                "revoke_project_grant"
            )
        } else if workspace_macos {
            workspace_manifest_commands!(
                "choose_project_root",
                "get_project_grant",
                "list_project_directory",
                "revoke_project_grant"
            )
        } else if plugin_management {
            model_manifest_commands!(
                "get_plugin_inventory",
                "open_plugin_management",
                "import_plugin_offer",
                "review_plugin_change",
                "close_plugin_management"
            )
        } else if project_worker {
            execution_manifest_commands!(
                "choose_project_root",
                "get_project_grant",
                "list_project_directory",
                "read_project_text",
                "revoke_project_grant",
                "get_project_task_setup",
                "send_project_task",
                "cancel_project_task",
                "read_project_task_status",
                "read_project_task_result",
                "read_project_task_link",
                "review_project_task_result"
            )
        } else if project_product {
            execution_manifest_commands!(
                "choose_project_root",
                "get_project_grant",
                "list_project_directory",
                "read_project_text",
                "revoke_project_grant"
            )
        } else if mac_metadata {
            execution_manifest_commands!(
                "choose_project_root",
                "get_project_grant",
                "list_project_directory",
                "revoke_project_grant"
            )
        } else if team_wave_product {
            execution_manifest_commands!("send_team_wave", "read_team_wave")
        } else if team_execution_product {
            execution_manifest_commands!()
        } else if team_product {
            team_manifest_commands!()
        } else if anthropic_runtime {
            model_manifest_commands!(
                "get_protocol_model_setup",
                "migrate_protocol_model_storage",
                "enable_protocol_model_runtime",
                "get_protocol_provider_profiles",
                "migrate_protocol_provider_profiles",
                "create_protocol_provider_profile",
                "set_protocol_provider_state",
                "activate_protocol_provider_profile",
                "disconnect_protocol_provider_profile",
                "send_protocol_model_message",
                "read_protocol_model_run_status",
                "cancel_protocol_model_run",
                "close_prior_protocol_model_run"
            )
        } else if model_discovery {
            model_manifest_commands!("discover_provider_models")
        } else if lsp_reviewed {
            model_manifest_commands!(
                "get_native_lsp_status",
                "start_native_lsp",
                "choose_native_lsp_document",
                "query_native_lsp_hover",
                "stop_native_lsp"
            )
        } else {
            model_manifest_commands!()
        }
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
