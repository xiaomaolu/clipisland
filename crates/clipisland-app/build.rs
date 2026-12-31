fn main() {
    println!("cargo:rerun-if-changed=clipisland.manifest");
    println!("cargo:rerun-if-changed=clipisland.rc");
    println!("cargo:rerun-if-changed=assets/clipisland.ico");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let version = env!("CARGO_PKG_VERSION");
        let manifest = include_str!("clipisland.manifest").replace("@VERSION@", version);
        std::fs::write(out.join("clipisland.manifest"), manifest).unwrap();
        let icon = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/clipisland.ico");
        let rc = include_str!("clipisland.rc")
            .replace("@ICON@", &icon.to_string_lossy().replace('\\', "/"))
            .replace(
                "@MANIFEST@",
                &out.join("clipisland.manifest")
                    .to_string_lossy()
                    .replace('\\', "/"),
            )
            .replace("@VERSION@", version)
            .replace("@NUMERIC@", &version.replace('.', ","));
        let path = out.join("clipisland.rc");
        std::fs::write(&path, rc).unwrap();
        embed_resource::compile(path, embed_resource::NONE)
            .manifest_required()
            .expect("Windows resources are required");
    }
}
