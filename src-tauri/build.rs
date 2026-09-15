fn main() {
    let testing = std::env::var_os("CARGO_FEATURE_TEST_HARNESS").is_some();
    if testing && std::env::var("PROFILE").as_deref() != Ok("debug") {
        panic!("test-harness is restricted to debug builds");
    }
    let manifest = if testing {
        include_str!("app.manifest").replace("requireAdministrator", "asInvoker")
    } else {
        include_str!("app.manifest").to_string()
    };
    let windows = tauri_build::WindowsAttributes::new()
        .app_manifest(manifest)
        .window_icon_path("icons/icon.ico");
    let attributes = tauri_build::Attributes::new().windows_attributes(windows);
    tauri_build::try_build(attributes).expect("failed to run tauri build script");
}
