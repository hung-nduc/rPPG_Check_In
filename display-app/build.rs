fn main() {
    rppg_build_info::embed::card("display");
    // The app's own commands need a permission each, so only the local pages named in
    // capabilities/ui.json may call them: the hub's pages (remote content) get none.
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "saved_hub",
            "discover_hubs",
            "probe_hub",
            "confirm_hub",
            "open_saved",
        ]),
    ))
    .expect("tauri build");
}
