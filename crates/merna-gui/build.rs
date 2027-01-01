//! Embeds the Windows icon, version resource and application manifest into `merna-gui.exe`.
//! No-op on other targets (macOS/Linux builds carry no Windows resources).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/merna.ico");
    println!("cargo:rerun-if-changed=../../assets/windows/merna-gui.exe.manifest");
    println!("cargo:rerun-if-changed=../../Cargo.toml");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Export the Optimus / PowerXpress request symbols defined in `main.rs` so the drivers run
    // the window on the discrete GPU.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=merna-gui=/EXPORT:NvOptimusEnablement");
        println!("cargo:rustc-link-arg-bin=merna-gui=/EXPORT:AmdPowerXpressRequestHighPerformance");
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../assets/merna.ico")
        .set_manifest_file("../../assets/windows/merna-gui.exe.manifest")
        .set_language(0x0409)
        .set("ProductName", "merna")
        .set(
            "FileDescription",
            "merna - Minecraft world generator and editor (GUI)",
        )
        .set("OriginalFilename", "merna-gui.exe")
        .set("InternalName", "merna-gui")
        .set("CompanyName", "merna contributors")
        .set(
            "LegalCopyright",
            "Copyright (C) merna contributors. AGPL-3.0-only",
        )
        .set("LegalTrademarks", "")
        .set("Comments", "https://github.com/honsda/merna")
        .set_version_info(
            winresource::VersionInfo::PRODUCTVERSION,
            version_num(&version),
        )
        .set_version_info(winresource::VersionInfo::FILEVERSION, version_num(&version));
    res.compile()
        .expect("embed Windows resources (rc.exe/link.exe from the MSVC toolchain are required)");
}

/// `0.1.0` -> `0.1.0.0` as the 64-bit `VS_FIXEDFILEINFO` version word.
fn version_num(v: &str) -> u64 {
    let mut parts = [0u32; 4];
    for (i, p) in v.split('.').take(4).enumerate() {
        parts[i] = p.parse().unwrap_or(0);
    }
    ((parts[0] as u64) << 48)
        | ((parts[1] as u64) << 32)
        | ((parts[2] as u64) << 16)
        | parts[3] as u64
}
