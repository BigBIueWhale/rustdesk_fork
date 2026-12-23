#!/usr/bin/env python3
"""Type-check the Rust code of the Windows release on Linux. `scripts/fast check windows` runs it in its sandbox.

`cargo check` for x86_64-pc-windows-msvc compiles no machine code and links nothing, so it needs neither Windows nor
Microsoft's compiler. Some build scripts want native parts, and get them as follows:

- Headers for bindgen (libvpx, libyuv, opus): the real headers of the pinned native libraries, parsed for the Windows
  target. Microsoft's headers are absent, and only <inttypes.h> is needed from them.
- C and C++ sources and Windows resources: this script stands in for the compiler and writes an empty output that
  nothing reads.
- libsodium: an empty file, because its build script only names the library for the linker.

So the check cannot see C and C++ code and whether Rust declares its functions correctly, resources and manifests,
missing symbols, and how the program behaves.
"""

import os
from pathlib import Path
import shutil
import subprocess
import sys

TARGET_DIR = Path("/cargo-target")
TOOLS, NATIVE = TARGET_DIR / "windows-tools", TARGET_DIR / "windows-native"
TRIPLE = "x86_64-pc-windows-msvc"
# What the Windows build compiles: the program, the setup program, the privacy cover, the guard of the package, then their
# tests and probes. Each is a cargo call of its own, because one call would unite the features of its packages and hide
# one that is missing.
STEPS = (
    "--package rustdesk --lib --features flutter",
    "--package rustdesk-portable-packer",
    "--manifest-path libs/privacy_cover/Cargo.toml --all-targets",
    "--manifest-path libs/msi_guard/Cargo.toml --all-targets",
    "--package rustdesk --lib --profile test --example probe_client --features flutter",
    "--package clipboard --lib --profile test",
    "--package hbb_common --lib --profile test",
    "--package rustdesk --example windows_cm_lifecycle_probe --features flutter,windows-cm-lifecycle-probe",
    "--package rustdesk --lib --features flutter,windows-full-peer-presentation-probe",
)


def stand_in(tool, arguments):
    """Answer one call of a build script to the C compiler, the librarian or the resource compiler."""
    prefix, content = {"llvm-lib": ("-out:", b"!<arch>\n"), "llvm-rc": ("/FO", bytes(64)), "clang-cl": ("-Fo", b"")}[tool]
    # Questions about the compiler itself, and cc's own test files, go to the real one.
    own = Path(os.environ.get("OUT_DIR", "/nonexistent"))
    if tool == "clang-cl" and ("-c" not in arguments or Path(arguments[-1]).parent == own):
        os.execv("/usr/bin/clang", ["clang", "--driver-mode=cl", f"--target={TRIPLE}", *arguments])
    output, = (word.removeprefix(prefix) for word in arguments if word.startswith(prefix))
    Path(output).write_bytes(content)


def prepare():
    for folder in (TOOLS, NATIVE):
        shutil.rmtree(folder, ignore_errors=True)
    (TOOLS / "include").mkdir(parents=True)
    for tool in ("clang-cl", "llvm-lib", "llvm-rc"):
        (TOOLS / tool).write_text(f'#!/bin/sh\nexec /usr/bin/python3 -I -S {Path(__file__).resolve()} {tool} "$@"\n')
        (TOOLS / tool).chmod(0o755)
    # clang brings its own <stdint.h>, whose types are Microsoft's for this target.
    (TOOLS / "include/inttypes.h").write_text("#include <stdint.h>\n")
    installed = NATIVE / "installed/x64-windows-static"
    (installed / "lib").mkdir(parents=True)
    for library in ("libsodium", "vpx", "yuv"):
        (installed / f"lib/{library}.lib").touch()
    (installed / "include").symlink_to("/inputs/native-headers")
    # The setup program contains the installer, which only Windows makes. This file goes away with the sandbox.
    installer = Path("target/rustdesk-setup-payload/rustdesk-installer.msi")
    installer.parent.mkdir(parents=True, exist_ok=True)
    installer.write_bytes(bytes.fromhex("d0cf11e0a1b11ae1"))
    # And the single file of the viewer contains the program.
    viewer = Path("target/rustdesk-viewer-payload/rustdesk-viewer.exe")
    viewer.parent.mkdir(parents=True, exist_ok=True)
    viewer.touch()
    suffix = TRIPLE.replace("-", "_")
    os.environ.pop("SODIUM_USE_PKG_CONFIG", None)
    os.environ.update({
        f"CC_{suffix}": str(TOOLS / "clang-cl"), f"CXX_{suffix}": str(TOOLS / "clang-cl"),
        f"AR_{suffix}": str(TOOLS / "llvm-lib"), "RUSTDESK_LLVM_RC": str(TOOLS / "llvm-rc"),
        "VCPKG_ROOT": str(NATIVE), f"BINDGEN_EXTRA_CLANG_ARGS_{suffix}": f"-isystem {TOOLS / 'include'}",
    })


def main():
    prepare()
    failed = [step for step in STEPS if subprocess.run(
        ["cargo", "check", "--offline", "--locked", "--color", "never", "--target", TRIPLE, *step.split()]).returncode]
    if failed:
        sys.exit("\n".join(["the Windows check failed for", *failed]))


if __name__ == "__main__":
    stand_in(sys.argv[1], sys.argv[2:]) if len(sys.argv) > 1 else main()
