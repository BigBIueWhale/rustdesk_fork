//! Runs the compiled build script itself: a build must link the pinned library or stop.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const TARGETS: [(&str, &str, &str, &str, &str); 4] = [
    ("linux", "x86_64", "x64-linux", "libsodium.a", "sodium"),
    ("android", "aarch64", "arm64-android", "libsodium.a", "sodium"),
    ("android", "x86_64", "x64-android", "libsodium.a", "sodium"),
    ("windows", "x86_64", "x64-windows-static", "libsodium.lib", "libsodium"),
];

fn build_script() -> PathBuf {
    let build = Path::new(env!("OUT_DIR")).ancestors().nth(2).unwrap();
    fs::read_dir(build)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_string_lossy().starts_with("libsodium-sys-"))
        .map(|path| path.join(format!("build-script-build{}", env::consts::EXE_SUFFIX)))
        .filter(|path| path.is_file())
        .max_by_key(|path| fs::metadata(path).unwrap().modified().unwrap())
        .expect("cargo built the build script before this test")
}

fn run(os: &str, arch: &str, variables: &[(&str, &Path)]) -> Output {
    Command::new(build_script())
        .env_clear()
        .env("CARGO_CFG_TARGET_OS", os)
        .env("CARGO_CFG_TARGET_ARCH", arch)
        .envs(variables.iter().copied())
        .output()
        .unwrap()
}

fn assert_refused(output: Output, reason: &str) {
    let (stdout, stderr) =
        (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(!output.status.success(), "the build went on: {stdout}");
    assert!(stderr.contains(reason), "unexpected reason: {stderr}");
    assert!(!stdout.contains("cargo:rustc-link"), "a library was linked: {stdout}");
}

struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Self {
        let root = env::temp_dir().join(format!("libsodium-sys-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn a_build_without_the_pinned_library_stops() {
    let root = Root::new("missing");
    for (os, arch, triplet, file, _) in TARGETS {
        assert_refused(run(os, arch, &[]), "VCPKG_ROOT is not set");
        // The override of the crate this one replaces must not select another library.
        assert_refused(run(os, arch, &[("SODIUM_LIB_DIR", &root.0)]), "VCPKG_ROOT is not set");
        let library = root.0.join("installed").join(triplet).join("lib").join(file);
        assert_refused(run(os, arch, &[("VCPKG_ROOT", &root.0)]), &library.display().to_string());
        // A directory of that name is not a library.
        fs::create_dir_all(&library).unwrap();
        assert_refused(run(os, arch, &[("VCPKG_ROOT", &root.0)]), "the pinned libsodium is missing");
    }
}

#[test]
fn a_target_without_a_pinned_library_stops() {
    let root = Root::new("target");
    for (os, arch) in [("linux", "aarch64"), ("macos", "aarch64"), ("windows", "x86")] {
        assert_refused(run(os, arch, &[("VCPKG_ROOT", &root.0)]), "no pinned libsodium is built for");
    }
}

#[test]
fn each_target_links_its_own_pinned_library() {
    let root = Root::new("present");
    for (os, arch, triplet, file, name) in TARGETS {
        let directory = root.0.join("installed").join(triplet).join("lib");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(file), b"!<arch>\n").unwrap();
        let output = run(os, arch, &[("VCPKG_ROOT", &root.0)]);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let stdout = String::from_utf8(output.stdout).unwrap();
        let linked: Vec<_> = stdout.lines().filter(|line| line.starts_with("cargo:rustc-")).collect();
        assert_eq!(linked, [
            format!("cargo:rustc-link-search=native={}", directory.display()),
            format!("cargo:rustc-link-lib=static={name}"),
        ]);
    }
}
