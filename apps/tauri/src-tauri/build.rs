fn main() {
    #[cfg(feature = "webview")]
    {
        println!("cargo:rerun-if-changed=../tauri.conf.json");
        println!("cargo:rerun-if-changed=../icons");
        println!("cargo:rerun-if-changed=capabilities");
        let attributes = tauri_build::Attributes::new()
            .config_path("../tauri.conf.json")
            .app_manifest(tauri_build::AppManifest::new().commands(&[
                "browser_list_scripts",
                "browser_upsert_script",
                "browser_delete_script",
                "browser_navigate",
                "browser_set_viewport",
                "browser_set_user_agent",
            ]));
        if let Err(err) = tauri_build::try_build(attributes) {
            panic!("tauri-build failed: {err}");
        }
    }
}
