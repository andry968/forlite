fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(
            tauri_build::AppManifest::new().commands(&[
                "install_mode",
                "open_url",
                "install_deb_update",
            ]),
        ),
    )
    .expect("failed to run tauri-build");
}
