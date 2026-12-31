fn main() {
    let smoke = std::env::var_os("CARGO_FEATURE_NATIVE_SMOKE").is_some();
    let transcript_smoke = std::env::var_os("CARGO_FEATURE_NATIVE_TRANSCRIPT_SMOKE").is_some();
    let runtime_smoke = std::env::var_os("CARGO_FEATURE_NATIVE_RUNTIME_SMOKE").is_some();
    let overlay = std::env::var("TAURI_CONFIG").unwrap_or_default();
    if runtime_smoke {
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
                && !overlay.contains("pixh-runtime-smoke"),
            "smoke overlay is invalid without the native-smoke feature"
        );
    }
    println!("cargo:rerun-if-changed=tauri.smoke-overlay.json");
    println!("cargo:rerun-if-changed=tauri.transcript-smoke-overlay.json");
    println!("cargo:rerun-if-changed=tauri.runtime-smoke-overlay.json");
    let commands: &'static [&'static str] = if runtime_smoke {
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
}
