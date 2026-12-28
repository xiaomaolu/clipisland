fn main() {
    println!("cargo:rerun-if-changed=clipisland.manifest");
    println!("cargo:rerun-if-changed=clipisland.rc");
    println!("cargo:rerun-if-changed=assets/clipisland.ico");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        let _ = embed_resource::compile("clipisland.rc", embed_resource::NONE);
    }
}
