#!/usr/bin/env python3
"""Compare the patched libyuv port with the pinned source it applies to.

    python3 -I scripts/test-libyuv-port.py libyuv-<commit>.tar.gz

A run is evidence only inside the R-S11dh verifier VM, in the pinned Debian builder
image whose GCC 8 compiles the shipped library, with its output retained. A run
anywhere else is exploratory. The container needs git, nm and 6 GiB of memory.

It builds the source twice, with only the CMake port patch and with every port
patch, and drives both through test-libyuv-port.cc. x64 only; it does not cover
the NEON kernels, the AVX-512 kernel that Clang enables, or the application.
"""

from concurrent.futures import ThreadPoolExecutor
import hashlib
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile

PORT = Path(__file__).resolve().parent.parent / "res/vcpkg/libyuv"
FIXTURE = Path(__file__).resolve().with_name("test-libyuv-port.cc")
BINDINGS = Path(__file__).resolve().parent.parent / "libs/scrap/build.rs"
REMOVED = {"ScalePlane", "ScalePlane_16", "ScalePlane_12", "UVScale", "ARGBScale",
           "ARGBAffineRow_C", "ARGBAffineRow_SSE2", "MJPGToI420", "I444ToI420"}
# The compiler and flags of the shipped x64 library, with Ubuntu's default hardening.
COMPILER = "/usr/bin/g++-8"
OPTIMIZED = ["-O3", "-DNDEBUG", "-fPIC"]
CHECKED = ["-O1", "-fsanitize=undefined", "-fno-sanitize=alignment",
           "-fno-sanitize-recover=undefined"]
LIBC = {"fclose", "fgets", "fopen", "free", "malloc", "memcpy", "memset", "strstr",
        "__memcpy_chk", "__stack_chk_fail", "_GLOBAL_OFFSET_TABLE_"}


def require(condition, message):
    if not condition:
        raise SystemExit(f"libyuv port: {message}")


def run(command, **options):
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            universal_newlines=True, timeout=300, **options)
    require(result.returncode == 0, f"{command[0]} failed: {result.stderr[-2000:]}")
    return result.stdout


def sources(tree):
    """The library's source list, exactly as its CMakeLists.txt defines it."""
    text = (tree / "CMakeLists.txt").read_text()
    listed = re.search(r"SET \( ly_source_files\n(.*?)\n\)", text, re.S)
    if listed is None:
        return sorted((tree / "source").glob("*.cc"))
    return [tree / "source" / name for name in re.findall(r"\$\{ly_src_dir\}/(\S+)", listed[1])]


def build(tree, output, flags):
    output.mkdir()
    command = [COMPILER, "-w", *flags, "-I", str(tree / "include")]

    def compile_one(source):
        target = output / (source.stem + ".o")
        run([*command, "-c", str(source), "-o", str(target)])
        return str(target)

    with ThreadPoolExecutor(max_workers=6) as pool:
        objects = list(pool.map(compile_one, sources(tree)))
    binary = output / "check"
    run([*command, "-Wl,--wrap=malloc", str(FIXTURE), *objects, "-o", str(binary)])
    return binary, objects


def outcome(binary, mode, function):
    result = subprocess.run([str(binary), mode, function], stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, universal_newlines=True, timeout=120)
    if result.returncode:
        return "overflow" if "runtime error:" in result.stderr else f"exit {result.returncode}"
    return re.search(r"result=(-?\d+)", result.stdout)[1]


def main():
    archive = Path(sys.argv[1])
    portfile = (PORT / "portfile.cmake").read_text()
    require(f"SHA512 {hashlib.sha512(archive.read_bytes()).hexdigest()}" in portfile,
            "the archive is not the pinned source")
    lists = [block.split() for block in re.findall(r"PATCHES\n((?:\s+\S+\.patch\n)+)", portfile)]
    require(len(lists) == 2 and lists[0] == lists[1], "the two source paths apply different patches")
    require(set(lists[0]) == {p.name for p in PORT.glob("*.patch")}, "a port patch is not applied")
    api = re.search(r'LIBYUV_API: &str = "(.*?)";', BINDINGS.read_text(), re.S)[1]
    functions = set(re.sub(r"[\\\s]", "", api).split("|")) - {"RotationMode"}

    with tempfile.TemporaryDirectory(prefix="libyuv-port-") as scratch:
        root = Path(scratch)
        for name, patches in (("before", lists[0][:1]), ("after", lists[0])):
            with tarfile.open(archive) as source:
                source.extractall(str(root / name))
            for patch in patches:
                run(["git", "apply", "--ignore-whitespace", "--whitespace=nowarn", str(PORT / patch)],
                    cwd=str(root / name), env={"PATH": "/usr/bin:/bin", "GIT_CEILING_DIRECTORIES": scratch})
        before, _ = build(root / "before", root / "before-optimized", OPTIMIZED)
        after, objects = build(root / "after", root / "after-optimized", OPTIMIZED)
        before_checked, _ = build(root / "before", root / "before-checked", CHECKED)
        after_checked, _ = build(root / "after", root / "after-checked", CHECKED)

        symbols = [line.split() for line in run(["nm", *objects]).splitlines()]
        defined = {fields[2] for fields in symbols if len(fields) == 3}
        needed = {fields[1] for fields in symbols if len(fields) == 2 and fields[0] == "U"}
        require(functions <= defined, f"missing API: {sorted(functions - defined)}")
        require(not defined & REMOVED, f"removed code is present: {sorted(defined & REMOVED)}")
        require(needed - defined <= LIBC, f"dangling references: {sorted(needed - defined - LIBC)}")

        pixels = run([str(after), "pixels"])
        require(pixels == run([str(before), "pixels"]), "patched pixels differ")
        require(pixels == run([str(after_checked), "pixels"]), "instrumented pixels differ")
        shapes = sum(map(int, re.findall(r"cases=(\d+)", pixels)))
        covered = {re.sub(r"\d+$", "", name) if name.startswith("ARGBRotate") else name
                   for name in re.findall(r"^pixels (\S+)", pixels, re.M)}
        require(covered == functions, "the fixture and the binding cover different functions")

        # far-*: rows 1 GiB apart. low: INT_MIN rows. wide: INT_MAX columns.
        calls = sorted(set(re.findall(r"^pixels (\S+)", pixels, re.M)))
        repaired = 0
        for mode, expected in (("far-source", "0"), ("far-target", "0"), ("far-flip", "0"),
                               ("low", "-1"), ("wide", "-1")):
            for call in calls:
                require(outcome(after_checked, mode, call) == expected, f"{mode} {call} is wrong")
                repaired += outcome(before_checked, mode, call) == "overflow"
        for call in calls:
            allocates = call in ("RGB565ToI420", "ARGBToNV12", "ABGRToNV12", "ARGBRotate180")
            require(outcome(after_checked, "no-memory", call) == ("1" if allocates else "0"),
                    f"no-memory {call} is wrong")
            require(not allocates or outcome(before_checked, "no-memory", call) == "exit -11",
                    f"no-memory {call} did not fault before")
        require(outcome(after_checked, "coalesce", "ABGRToARGB") == "0", "coalesce is wrong")
        require(outcome(before_checked, "coalesce", "ABGRToARGB") == "overflow", "coalesce did not overflow before")
    print(f"libyuv port: ok functions={len(functions)} identical_shapes={shapes} "
          f"overflows_before={repaired + 1} overflows_after=0 null_writes_before=4 null_writes_after=0 arch=x64")


if __name__ == "__main__":
    main()
