fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "get_snapshot",
            "queue_run",
            "request_cancel",
            "create_workspace",
            "select_workspace",
        ]),
    ))
    .expect("PIXH native configuration invalid");
}
