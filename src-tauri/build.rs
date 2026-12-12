fn main() {
    let testing = std::env::var_os("CARGO_FEATURE_TEST_HARNESS").is_some();
    if testing && std::env::var("PROFILE").as_deref() != Ok("debug") {
        panic!("test-harness is restricted to debug builds");
    }
    let manifest = include_str!("app.manifest");
    let manifest = if testing {
        manifest.replace("requireAdministrator", "asInvoker")
    } else {
        manifest.to_owned()
    };
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("gpu-tuner.manifest"), manifest).unwrap();
    for path in ["desktop.rc", "app.manifest", "icons/icon.ico"] {
        println!("cargo:rerun-if-changed={path}");
    }
    embed_resource::compile_for_everything(
        "desktop.rc",
        embed_resource::ParamsMacrosAndIncludeDirs(embed_resource::NONE, [out.as_os_str()]),
    )
    .manifest_required()
    .expect("Windows desktop resources");
}
