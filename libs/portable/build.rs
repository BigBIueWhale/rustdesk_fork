use std::{env, error::Error, fs::File, io, path::PathBuf};

#[path = "src/decompress.rs"]
#[allow(dead_code)]
mod decompress;

#[path = "src/installer_package.rs"]
mod installer_package;

#[path = "src/package_format.rs"]
mod package_format;

#[path = "src/viewer_package.rs"]
#[allow(dead_code)]
mod viewer_package;

#[path = "../../res/windows_resource.rs"]
mod windows_resource;

fn main() -> Result<(), Box<dyn Error>> {
    if env::var("CARGO_CFG_TARGET_OS")? == "windows" {
        let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "CARGO_MANIFEST_DIR is not set")
        })?);
        let root = manifest_dir
            .parent()
            .and_then(|libs| libs.parent())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "portable crate is not beneath repository root",
                )
            })?;
        let msi = root.join("target/rustdesk-setup-payload/rustdesk-installer.msi");
        println!("cargo:rerun-if-changed={}", msi.display());
        println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
        let output = PathBuf::from(env::var_os("OUT_DIR").ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "OUT_DIR is not set")
        })?);
        installer_package::generate(&msi, &output)?;
        let viewer = root.join("target/rustdesk-viewer-payload");
        println!("cargo:rerun-if-changed={}", viewer.display());
        viewer_package::pack(&viewer, &mut File::create(output.join("viewer.bin"))?)?;
        if env::var("CARGO_CFG_TARGET_ENV")? == "msvc" {
            restrict_dll_search();
        }
        compile_windows_resource()?;
    }
    Ok(())
}

/// Setup runs as administrator from a folder that others can write to, such as Downloads, and the viewer from a stick.
/// Windows looks there before System32 for each imported DLL that is not in its KnownDLLs list.
fn restrict_dll_search() {
    // From Windows 10 version 1607, this makes the loader resolve the imports in System32 only.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    // Older versions ignore that flag. These are the imports of both programs and of the Rust standard library that
    // are not KnownDLLs. They load at their first use, after main has called SetDefaultDllDirectories. Rust 1.75 takes its
    // random numbers from bcrypt, and newer versions take them from bcryptprimitives.
    for dll in ["msi", "bcrypt", "bcryptprimitives", "rstrtmgr", "userenv", "wer"] {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}.dll");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
}

fn compile_windows_resource() -> Result<(), Box<dyn Error>> {
    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "CARGO_MANIFEST_DIR is not set"))?;
    let resource_root = manifest_dir
        .parent()
        .and_then(|libs| libs.parent())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "portable crate is not beneath repository root",
            )
        })?;
    windows_resource::compile(
        env!("CARGO_PKG_VERSION"),
        resource_root,
        "libs/portable/manifest.xml",
    )
}
