//! Links the libsodium that `scripts/online-fetch.sh` and `scripts/build-windows.ps1` build from the pinned
//! source in `res/vcpkg/libsodium`. A build without it fails: there is no other copy to fall back to.

use std::{env, path::PathBuf};

fn main() -> Result<(), String> {
    println!("cargo:rerun-if-env-changed=SODIUM_USE_PKG_CONFIG");
    println!("cargo:rerun-if-env-changed=VCPKG_ROOT");

    // Only the development and Apple conformance images set this. They check code against their
    // distribution's libsodium and produce nothing that ships.
    if env::var_os("SODIUM_USE_PKG_CONFIG").is_some() {
        println!("cargo:warning=development build: links the system libsodium, not the pinned one");
        return pkg_config::probe_library("libsodium")
            .map(drop)
            .map_err(|error| format!("SODIUM_USE_PKG_CONFIG is set, but: {error}"));
    }

    let variable = |name: &str| env::var(name).map_err(|error| format!("{name}: {error}"));
    let (os, arch) = (variable("CARGO_CFG_TARGET_OS")?, variable("CARGO_CFG_TARGET_ARCH")?);
    let (triplet, name, file) = match (os.as_str(), arch.as_str()) {
        ("linux", "x86_64") => ("x64-linux", "sodium", "libsodium.a"),
        ("android", "aarch64") => ("arm64-android", "sodium", "libsodium.a"),
        ("android", "x86_64") => ("x64-android", "sodium", "libsodium.a"),
        ("windows", "x86_64") => ("x64-windows-static", "libsodium", "libsodium.lib"),
        _ => return Err(format!("no pinned libsodium is built for {os} on {arch}")),
    };
    let root = env::var_os("VCPKG_ROOT")
        .ok_or("VCPKG_ROOT is not set, so the pinned libsodium cannot be found")?;
    let directory = PathBuf::from(root).join("installed").join(triplet).join("lib");
    let library = directory.join(file);
    if !library.is_file() {
        return Err(format!("the pinned libsodium is missing: {}", library.display()));
    }
    println!("cargo:rerun-if-changed={}", library.display());
    println!("cargo:rustc-link-search=native={}", directory.display());
    println!("cargo:rustc-link-lib=static={name}");
    Ok(())
}
