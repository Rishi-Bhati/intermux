//! Windows build steps: carry the engine and `wintun.dll` inside the exe, and give it a manifest,
//! an icon and version information. Does nothing for other targets except create empty payload files.

use std::path::{Path, PathBuf};

/// Copies the file named by `variable` to `OUT_DIR/name`, or writes an empty one for a development build.
fn stage(out_dir: &Path, variable: &str, name: &str) {
    println!("cargo:rerun-if-env-changed={variable}");
    let target = out_dir.join(name);
    match std::env::var_os(variable).map(PathBuf::from) {
        Some(source) => {
            println!("cargo:rerun-if-changed={}", source.display());
            std::fs::copy(&source, &target).unwrap_or_else(|e| {
                panic!(
                    "{variable} points at {}, which cannot be read: {e}",
                    source.display()
                )
            });
        }
        None => std::fs::write(&target, b"").expect("cannot write the empty payload placeholder"),
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    stage(&out_dir, "INTERMUX_ENGINE_EXE", "intermux-net.exe");
    stage(&out_dir, "INTERMUX_WINTUN_DLL", "wintun.dll");
    stage(&out_dir, "INTERMUX_NOTICES_GZ", "THIRD_PARTY_NOTICES.md.gz");
    println!("cargo:rerun-if-env-changed=INTERMUX_ENGINE_VERSION");
    let version = std::env::var("INTERMUX_ENGINE_VERSION").unwrap_or_default();
    println!("cargo:rustc-env=INTERMUX_ENGINE_VERSION={version}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/intermux.ico");
    println!("cargo:rerun-if-changed=assets/intermux.manifest");
    let package = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/intermux.ico")
        .set_manifest_file("assets/intermux.manifest")
        .set("ProductName", "InterMux")
        .set("FileDescription", "InterMux")
        .set("CompanyName", "InterMux")
        .set("OriginalFilename", "InterMux.exe")
        .set("ProductVersion", &package)
        .set("FileVersion", &package);
    if let Err(error) = resource.compile() {
        // A release exe without its manifest would run with the wrong DPI and no icon: fail loudly.
        if std::env::var("PROFILE").as_deref() == Ok("release") {
            panic!("could not embed the Windows resources: {error}");
        }
        println!("cargo:warning=could not embed the Windows resources: {error}");
    }
}
