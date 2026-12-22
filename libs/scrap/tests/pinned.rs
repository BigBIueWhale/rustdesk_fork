//! Runs the compiled build script itself: without the pinned libvpx and libyuv, a build must stop.
#![cfg(target_os = "linux")]

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn build_script() -> PathBuf {
    let build = Path::new(env!("OUT_DIR")).ancestors().nth(2).unwrap();
    fs::read_dir(build)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_string_lossy().starts_with("scrap-"))
        .map(|path| path.join("build-script-build"))
        .filter(|path| path.is_file())
        .max_by_key(|path| fs::metadata(path).unwrap().modified().unwrap())
        .expect("cargo built the build script before this test")
}

fn assert_refused(variables: &[(&str, &Path)], reason: &str) {
    let output = Command::new(build_script())
        .env_clear()
        .env("TARGET", "x86_64-unknown-linux-gnu")
        .env("CARGO_CFG_TARGET_OS", "linux")
        .env("CARGO_CFG_TARGET_ARCH", "x86_64")
        .env("CARGO_MANIFEST_DIR", env!("CARGO_MANIFEST_DIR"))
        .env("OUT_DIR", env::temp_dir())
        // The development images build with `linux-pkg-config`. These select the path that release builds take.
        .env("NO_PKG_CONFIG_libvpx", "1")
        .env("NO_PKG_CONFIG_libyuv", "1")
        .envs(variables.iter().copied())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "the build went on: {}", String::from_utf8_lossy(&output.stdout));
    assert!(stderr.contains(reason), "expected {:?}: {}", reason, stderr);
}

#[test]
fn a_build_without_the_pinned_libraries_stops() {
    let root = env::temp_dir().join(format!("scrap-pinned-{}", std::process::id()));
    let (pinned, other) = (root.join("pinned"), root.join("other"));
    let directory = pinned.join("installed/x64-linux/lib");
    fs::create_dir_all(&directory).unwrap();
    fs::create_dir_all(other.join("x64-linux/lib")).unwrap();
    for library in ["libvpx.a", "libyuv.a"] {
        fs::write(other.join("x64-linux/lib").join(library), b"!<arch>\n").unwrap();
    }

    assert_refused(&[], "Couldn't find VCPKG_ROOT");
    let missing = |name: &str| format!("the pinned {} is missing: {}/{}.a", name, directory.display(), name);
    // This variable once selected another tree.
    let variables: [(&str, &Path); 2] = [("VCPKG_ROOT", &pinned), ("VCPKG_INSTALLED_ROOT", &other)];
    assert_refused(&variables, &missing("libyuv"));
    fs::write(directory.join("libyuv.a"), b"!<arch>\n").unwrap();
    assert_refused(&variables, &missing("libvpx"));

    fs::remove_dir_all(&root).unwrap();
}
