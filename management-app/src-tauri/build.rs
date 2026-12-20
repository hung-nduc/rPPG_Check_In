fn main() {
    // The app's own commands need a permission each, so only windows named in
    // capabilities/ui.json may call them: the hub's pages get none.
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(
            tauri_build::AppManifest::new().commands(&[
                "current_hub",
                "discover_hubs",
                "probe_hub",
                "confirm_hub",
                "about_info",
                "open_plain",
                "close_me",
                "parse_address",
            ]),
        ),
    )
    .expect("tauri build");
}
