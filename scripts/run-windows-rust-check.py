#!/usr/bin/env python3
"""Type-check the Rust code of the Windows release on Linux.

Usage, only inside the focused-test container of the verifier VM:
    run-windows-rust-check.py

`cargo check` for x86_64-pc-windows-msvc compiles no machine code and links nothing, so it needs neither
Windows nor Microsoft's compiler. It covers names, types and borrows in the code that the features of each step
and this target select. Code behind another `cfg` is not reported.
Some build scripts want native parts, and get them as follows:

- Headers for bindgen (libvpx, libyuv, opus): the real headers of the pinned native libraries, parsed for
  the Windows target. Microsoft's headers are absent, and only <inttypes.h> is needed from them.
- C and C++ sources and Windows resources: not compiled. This script stands in for the compiler, writes an
  empty output that nothing reads, and records the source. The result lists all of them.
- libsodium: an empty file, because its build script only names the library for the linker.

So the check cannot see: C and C++ code and whether Rust declares its functions correctly, resources and
manifests, missing or doubly defined symbols and DLL imports, anything that needs code generation, and how
the program behaves. The C++ file of machine-uid is not even listed: that package's build script looks at the
building machine and asks for nothing here.
"""

import errno
import json
import os
from pathlib import Path
import re
import signal
import shutil
import socket
import subprocess
import sys
import tarfile
import time


SOURCE = Path("/source")
TARGET_DIR = Path("/cargo-target")
HEADERS = Path("/inputs/native-headers")
TOOLS = TARGET_DIR / "windows-tools"
SKIPPED = TOOLS / "skipped"
TRIPLE = "x86_64-pc-windows-msvc"
RUST_VERSION = "1.75.0"
IMAGE_TOOLCHAIN = Path(f"/usr/local/rustup/toolchains/{RUST_VERSION}-x86_64-unknown-linux-gnu")
WINDOWS_STD = Path("/inputs/rust-std-windows.tar.xz")
TOOLCHAIN = TARGET_DIR / "windows-toolchain"
TOTAL_SECONDS = 1500
RENDERED_LINES = 900
LISTED_ERRORS = 180

# The packages whose build scripts may ask for a C compiler. A new one must be added here by hand, so that
# nobody takes its C code for checked.
NATIVE_PACKAGES = {"clipboard", "dart-sys", "mozjpeg-sys", "rustdesk", "rustdesk-portable-packer",
                   "webm-sys", "zstd-sys"}
# Our own native sources. A build script that decided by the building machine would not ask for them.
OWN_NATIVE = {("clipboard", "src/windows/wf_cliprdr.c"), ("rustdesk", "src/platform/windows.cc"),
              ("rustdesk", "resource.rc"), ("rustdesk-portable-packer", "resource.rc")}

COVER = "libs/privacy_cover"
FLUTTER = ["--features", "flutter"]
# (step, workspace directory, cargo arguments, files that the compiler must have read)
# The arguments are those of build.py and scripts/build-windows.ps1. Each step is its own cargo call, because
# one call would unite the features of its packages and hide a feature that one of them lacks.
SHIPPED = (
    ("library", ".", ["--release", "--package", "rustdesk", "--lib", *FLUTTER], (
        "src/platform/windows.rs", "src/platform/windows/ipc_listener.rs",
        "src/privacy_mode/win_topmost_window.rs", "src/flutter_ffi.rs", "src/bridge_generated.io.rs",
        "libs/hbb_common/src/fs.rs", "libs/hbb_common/src/platform/windows.rs",
        "libs/scrap/src/common/dxgi.rs", "libs/scrap/src/dxgi/mod.rs",
        "libs/clipboard/src/platform/windows.rs", "libs/enigo/src/win/win_impl.rs",
        "libs/portable_pty/src/win/conpty.rs", "libs/arboard/src/platform/windows.rs", "libs/arboard/src/dib.rs")),
    ("setup", ".", ["--release", "--package", "rustdesk-portable-packer"], ("libs/portable/src/main.rs",)),
    ("privacy-cover", COVER, ["--release"], (f"{COVER}/src/main.rs", f"{COVER}/src/cover.rs")),
)
# What the Windows build runs before it makes the artifacts, in the development profile like there.
TESTS = (
    ("library-tests", ".", ["--profile", "test", "--package", "rustdesk", "--lib",
                            "--example", "probe_client", *FLUTTER],
     ("src/platform/windows.rs", "examples/probe_client.rs")),
    ("clipboard-tests", ".", ["--profile", "test", "--package", "clipboard", "--lib"],
     ("libs/clipboard/src/platform/windows.rs",)),
    ("hbb-common-tests", ".", ["--profile", "test", "--package", "hbb_common", "--lib"],
     ("libs/hbb_common/src/platform/windows.rs",)),
    ("privacy-cover-tests", COVER, ["--profile", "test"], (f"{COVER}/src/cover.rs",)),
    ("helper-probe", ".", ["--package", "rustdesk", "--example", "windows_cm_lifecycle_probe",
                           "--features", "flutter,windows-cm-lifecycle-probe"],
     ("examples/windows_cm_lifecycle_probe.rs",)),
    ("probe-client", ".", ["--release", "--package", "rustdesk", "--example", "probe_client", *FLUTTER],
     ("examples/probe_client.rs",)),
    ("presentation-probe", ".", ["--release", "--package", "rustdesk", "--lib",
                                 "--features", "flutter,windows-full-peer-presentation-probe"],
     ("src/direct_service.rs",)),
)


class Failure(Exception):
    pass


def stand_in(tool, arguments):
    """Answer one call of a build script to the C compiler, the librarian or the resource compiler."""
    if tool == "llvm-lib":
        output = [word[5:] for word in arguments if word.startswith("-out:")]
        content = b"!<arch>\n"
    elif tool == "llvm-rc":
        output = [word[3:] for word in arguments if word.startswith("/FO")]
        content = bytes(64)
    else:
        # Questions about the compiler itself, and cc's own test files, go to the real one.
        own = Path(os.environ.get("OUT_DIR", "/nonexistent"))
        if "-c" not in arguments or Path(arguments[-1]).parent == own:
            os.execv("/usr/bin/clang", ["clang", "--driver-mode=cl", f"--target={TRIPLE}", *arguments])
        output = [word[3:] for word in arguments if word.startswith("-Fo")]
        content = b""
    if len(output) != 1:
        sys.exit(f"{tool}: the output of this call is unclear: {arguments}")
    if tool != "llvm-lib":
        package = os.environ.get("CARGO_PKG_NAME", "")
        if package not in NATIVE_PACKAGES:
            sys.exit(f"{tool}: {package!r} has native code that NATIVE_PACKAGES does not name: {arguments[-1]}")
        root = os.environ["CARGO_MANIFEST_DIR"]
        path = arguments[-1]
        name = os.path.relpath(os.path.join(root, path), root)
        record = json.dumps([package, os.path.basename(path) if tool == "llvm-rc" else name]) + "\n"
        with open(SKIPPED, "ab", buffering=0) as stream:
            stream.write(record.encode("utf-8"))
    Path(output[0]).write_bytes(content)


def show(lines):
    """Print foreign output, marked so that it cannot be read as one of this script's records."""
    for line in lines:
        print(f"| {line}")


def require_offline():
    with socket.socket() as canary:
        try:
            canary.connect(("192.0.2.1", 9))
        except OSError as error:
            if error.errno != errno.ENETUNREACH:
                raise
        else:
            raise Failure("the offline canary connected")
    print("R-B10 canary: build confirmed network-isolated (offline compile stage).", flush=True)


def prepare_toolchain():
    """Copy the image's toolchain and add the standard library of the Windows target to the copy."""
    shutil.copytree(IMAGE_TOOLCHAIN, TOOLCHAIN, symlinks=True, ignore=shutil.ignore_patterns("share"))
    prefix = f"rust-std-{RUST_VERSION}-{TRIPLE}/rust-std-{TRIPLE}/lib/rustlib/{TRIPLE}/"
    with tarfile.open(WINDOWS_STD, "r:xz") as archive:
        for member in archive:
            if not member.name.startswith(prefix) or not member.isfile():
                continue
            name = Path(member.name[len(prefix):])
            if ".." in name.parts:
                raise Failure(f"unsafe name in the standard library archive: {member.name}")
            output = TOOLCHAIN / "lib/rustlib" / TRIPLE / name
            output.parent.mkdir(parents=True, exist_ok=True)
            with open(output, "xb") as stream:
                shutil.copyfileobj(archive.extractfile(member), stream)
    os.environ.update({"RUSTC": str(TOOLCHAIN / "bin/rustc"), "PATH": f"{TOOLCHAIN}/bin:/usr/bin:/bin"})
    library = subprocess.run(["rustc", "--print", "target-libdir", "--target", TRIPLE], check=True,
                             capture_output=True, text=True).stdout.strip()
    if library != str(TOOLCHAIN / "lib/rustlib" / TRIPLE / "lib") or not list(Path(library).glob("libcore-*.rlib")):
        raise Failure(f"the compiler does not use the private copy of the toolchain: {library}")


def prepare():
    TOOLS.mkdir(mode=0o700)
    SKIPPED.touch()
    for tool in ("clang-cl", "llvm-lib", "llvm-rc"):
        path = TOOLS / tool
        path.write_text(f'#!/bin/sh\nexec /usr/bin/python3 -I -S {SOURCE}/scripts/run-windows-rust-check.py {tool} "$@"\n')
        path.chmod(0o500)
    # clang brings its own <stdint.h>, whose types are Microsoft's for this target.
    include = TOOLS / "include"
    include.mkdir()
    (include / "inttypes.h").write_text("#include <stdint.h>\n")
    native = TARGET_DIR / "windows-native/installed/x64-windows-static"
    (native / "lib").mkdir(parents=True)
    for library in ("libsodium", "vpx", "yuv"):
        (native / f"lib/{library}.lib").touch()
    (native / "include").symlink_to(HEADERS)
    suffix = TRIPLE.replace("-", "_")
    os.environ.pop("SODIUM_USE_PKG_CONFIG", None)
    os.environ.update({
        "CARGO_BUILD_JOBS": "3", "CARGO_INCREMENTAL": "0",
        "CARGO_PROFILE_DEV_DEBUG": "0", "CARGO_PROFILE_TEST_DEBUG": "0",
        f"CC_{suffix}": str(TOOLS / "clang-cl"), f"CXX_{suffix}": str(TOOLS / "clang-cl"),
        f"AR_{suffix}": str(TOOLS / "llvm-lib"), "RUSTDESK_LLVM_RC": str(TOOLS / "llvm-rc"),
        "VCPKG_ROOT": str(TARGET_DIR / "windows-native"),
        f"BINDGEN_EXTRA_CLANG_ARGS_{suffix}": f"-isystem {include}",
    })


def cargo(step, workspace, arguments, deadline):
    """Run one step; return cargo's status, its messages and its other output."""
    log = TARGET_DIR / f"windows-check-{step}.json"
    command = ["cargo", "check", "--offline", "--locked", "--keep-going", "--target", TRIPLE,
               "--message-format=json", "--color", "never", *arguments]
    print(f"WINDOWS_CHECK_STEP=started step={step} command={' '.join(command)}", flush=True)
    with open(log, "xb") as stream:
        process = subprocess.Popen(command, cwd=SOURCE / workspace, stdin=subprocess.DEVNULL, stdout=stream,
                                   stderr=subprocess.STDOUT, start_new_session=True)
        try:
            status = process.wait(timeout=max(1, deadline - time.monotonic()))
        except subprocess.TimeoutExpired:
            status = None
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait()
    messages, other = [], []
    with open(log, encoding="utf-8", errors="replace") as stream:
        for line in stream:
            if line.startswith('{"reason":'):
                messages.append(json.loads(line))
            else:
                other.append(line.rstrip("\n"))
    return status, messages, other


def sources(artifact, workspace):
    """The files of this repository that the compiler read for one artifact, from its dependency file."""
    read = set()
    for name in artifact["filenames"]:
        match = re.fullmatch(rf"({TARGET_DIR}/{TRIPLE}/[a-z]+/(?:deps|examples))/lib(.+)\.rmeta", name)
        if not match:
            continue
        for line in Path(match[1], f"{match[2]}.d").read_text(encoding="utf-8").splitlines():
            if line.startswith("#") or not line.endswith(":"):
                continue
            path = Path(os.path.normpath(SOURCE / workspace / line[:-1]))
            if path.is_relative_to(SOURCE):
                read.add(str(path.relative_to(SOURCE)))
    return read


def check(step, workspace, arguments, required, deadline, errors):
    """Run one step and return the repository files that it checked."""
    started = time.monotonic()
    status, messages, other = cargo(step, workspace, arguments, deadline)
    found, warnings, read, finished = 0, 0, set(), []
    for message in messages:
        if message["reason"] == "build-finished":
            finished.append(message["success"])
        elif message["reason"] == "compiler-artifact" and "custom-build" not in message["target"]["kind"]:
            read |= sources(message, workspace)
        elif message["reason"] == "compiler-message":
            detail = message["message"]
            warnings += detail["level"] == "warning"
            if not detail["level"].startswith("error") or detail["message"].startswith("aborting due to"):
                continue
            found += 1
            span = next((span for span in detail["spans"] if span["is_primary"]), None)
            place = f"{span['file_name']}:{span['line_start']}:{span['column_start']}" if span else "no place"
            code = f"[{detail['code']['code']}]" if detail["code"] else ""
            line = f"{message['target']['name']}: {place}: error{code}: {detail['message']}".replace("\n", " ")
            errors.setdefault(line, detail["rendered"] or line)
    if status == 0 and finished == [True] and not found:
        unread = sorted(set(required) - read)
        if unread:
            raise Failure(f"step={step}: cargo succeeded, but the compiler did not read {unread}")
        print(f"WINDOWS_CHECK_STEP=pass step={step} files={len(read)} warnings={warnings} "
              f"seconds={time.monotonic() - started:.0f}", flush=True)
        return read
    # What is not a compiler message: failed build scripts and errors of cargo itself.
    progress = re.compile(r"\s*(Blocking|Checking|Compiling|Finished|Fresh) |\s*$")
    show([line for line in other if not progress.match(line)][-120:])
    raise Failure(f"step={step}: status={'timeout' if status is None else status} errors={found}")


def main():
    if len(sys.argv) != 1 or os.geteuid() == 0 or Path.cwd() != SOURCE:
        raise Failure("usage: run-windows-rust-check.py, in the read-only source, as an ordinary user")
    require_offline()
    prepare_toolchain()
    prepare()
    deadline = time.monotonic() + TOTAL_SECONDS
    errors, failures, read = {}, [], set()
    for group in (SHIPPED, TESTS):
        for step in group:
            try:
                read |= check(*step, deadline, errors)
            except Failure as failure:
                print(f"WINDOWS_CHECK_STEP=fail {failure}", flush=True)
                failures.append(str(failure))
        if failures:
            # The tests contain the shipped code, so they would only repeat its errors.
            break
    if errors:
        show("\n".join(errors.values()).splitlines()[:RENDERED_LINES])
        for line in list(errors)[:LISTED_ERRORS]:
            print(f"WINDOWS_CHECK_ERROR {line}")
        print(f"WINDOWS_CHECK_ERRORS={len(errors)}")
    if failures:
        raise Failure(" | ".join(failures))

    skipped = {tuple(json.loads(line)) for line in SKIPPED.read_text(encoding="utf-8").splitlines()}
    absent = sorted(OWN_NATIVE - skipped)
    if absent:
        raise Failure(f"these build scripts did not ask for their native code: {absent}")
    for package in sorted({package for package, _ in skipped}):
        names = sorted(name for owner, name in skipped if owner == package)
        shown = ",".join(names) if any(owner == package for owner, _ in OWN_NATIVE) else "third-party"
        print(f"WINDOWS_CHECK_NOT_COMPILED package={package} files={len(names)} names={shown}")
    present = {str(path.relative_to(SOURCE)) for top in ("src", "libs") for path in (SOURCE / top).rglob("*.rs")}
    for name in sorted(present - read):
        print(f"WINDOWS_CHECK_NOT_READ {name}")
    print(f"WINDOWS_CHECK=pass steps={len(SHIPPED) + len(TESTS)} files={len(present & read)} "
          f"not_read={len(present - read)} not_compiled={len(skipped)}", flush=True)


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] in ("clang-cl", "llvm-lib", "llvm-rc"):
        stand_in(sys.argv[1], sys.argv[2:])
        sys.exit(0)
    try:
        main()
    except (Failure, OSError, ValueError, KeyError, subprocess.SubprocessError) as failure:
        # On stdout like the rest: the two streams of a container arrive in no fixed order.
        print(f"WINDOWS_CHECK=fail {failure!r}", flush=True)
        sys.exit(1)
