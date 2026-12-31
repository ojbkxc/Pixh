fn main() {
    let smoke = std::env::var_os("CARGO_FEATURE_NATIVE_SMOKE").is_some();
    let overlay = std::env::var("TAURI_CONFIG").unwrap_or_default();
    if smoke {
        assert_eq!(
            overlay.trim(),
            include_str!("tauri.smoke-overlay.json").trim(),
            "native-smoke requires the exact private configuration overlay"
        );
    } else {
        assert!(
            !overlay.contains("pixh-native-smoke")
                && !overlay.contains("com.ojbkxc.pixh.native-smoke"),
            "smoke overlay is invalid without the native-smoke feature"
        );
    }
    println!("cargo:rerun-if-changed=tauri.smoke-overlay.json");
    let commands: &'static [&'static str] = if smoke {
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
