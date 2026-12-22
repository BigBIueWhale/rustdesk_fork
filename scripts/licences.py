#!/usr/bin/env python3
"""Collect the licence texts of everything that is in a package, for the page that the About page opens.

    scripts/licences.py linux|windows|android TRIPLET    writes flutter/NOTICES before Flutter builds
    scripts/licences.py check FILE                       looks into the finished flutter_assets/NOTICES.Z

Flutter collects the texts of itself and of the Dart packages. If flutter/NOTICES exists, it adds that, and compresses all
of it into the one file NOTICES.Z of the package. The texts here come from the sources that are compiled: our own licence,
the Rust packages that cargo names for the target, the C libraries that were built for TRIPLET under VCPKG_ROOT, and the
Java libraries of flutter/android/java-libraries.txt, which Gradle compares with what it puts into the app. The texts
that none of these sources contains are in scripts/licences. A package without any text stops the build.
"""

import gzip
import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OWN = os.path.join(ROOT, "scripts", "licences")
SEPARATOR = "-" * 80
NAME = re.compile(r"((un)?licen[sc]e|copying|copyright|notice|patents)([-_. ].*)?$", re.IGNORECASE)
# Not compiled into the program, or another licence than the one that applies to us.
SKIPPED = {"tests", "test", "examples", "benches", "vendor", ("zstd-sys", "COPYING")}
# A package without a text whose repository has one, in another package.
SAME_REPOSITORY = {"alloc-stdlib": "alloc-no-stdlib"}
# The target and what cargo builds for it, as build.py and scripts/build do.
CARGO = {
    "linux": ("x86_64-unknown-linux-gnu", ["rustdesk", "rustdesk-screen"], "rustdesk/flutter,rustdesk/unix-file-copy-paste"),
    "windows": ("x86_64-pc-windows-msvc", ["rustdesk", "rustdesk-portable-packer"], "rustdesk/flutter"),
    "android": ("aarch64-linux-android", ["rustdesk"], "rustdesk/flutter"),
}


def read(*path):
    with open(os.path.join(*path), encoding="utf-8", errors="replace") as file:
        return file.read().strip("\n")


def cargo(*words):
    return subprocess.run(["cargo", *words, "--offline", "--locked"], cwd=ROOT, check=True, stdout=subprocess.PIPE,
                          universal_newlines=True, encoding="utf-8").stdout


def texts(package):
    """The licence files of a package. Of two licences to choose from, the short one of MIT is enough."""
    top, found = os.path.dirname(package["manifest_path"]), {}
    for directory, names, files in os.walk(top):
        names[:] = sorted(name for name in names if name not in SKIPPED and not name.startswith("."))
        for name in sorted(files):
            if NAME.match(name) and not name.endswith((".rs", ".py", ".c", ".h")) and (package["name"], name) not in SKIPPED:
                found[os.path.relpath(os.path.join(directory, name), top)] = read(directory, name)
    choice = re.split(r" OR |/", package["license"] or "")
    if "MIT" in choice and any("ermission is hereby granted, free of charge" in found[name] for name in found):
        other = re.compile(r"apache|boost|bsl|zlib|unlicense|0bsd|llvm", re.IGNORECASE)
        found = {name: text for name, text in found.items() if os.sep in name or not other.search(name)}
    return list(found.values())


def rust(system):
    target, packages, features = CARGO[system]
    roots = [word for package in packages for word in ("--package", package)]
    tree = cargo("tree", "--target", target, *roots, "--features", features, "--edges", "normal,no-proc-macro",
                 "--prefix", "none", "--format", "{p}")
    linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
    every = json.loads(cargo("metadata", "--format-version", "1"))["packages"]

    def common(licence):
        """The text of a licence that names nobody, from a package that has it."""
        for package in sorted(every, key=lambda package: package["name"]):
            if package["license"] == licence and len(texts(package)) == 1:
                return texts(package)[0]
        sys.exit("licences: no package has the text of " + licence)

    yield "Rust standard library", common("Apache-2.0")
    for package in every:
        if (package["name"], "v" + package["version"]) not in linked:
            continue
        if os.path.samefile(os.path.dirname(package["manifest_path"]), ROOT):
            continue
        name, licence, found = package["name"], package["license"] or "", texts(package)
        if not found and package["source"] is None and licence in ("", "AGPL-3.0"):
            continue  # Ours, under the licence of the program.
        if not found and name in SAME_REPOSITORY:
            [other] = [one for one in every if one["name"] == SAME_REPOSITORY[name]]
            found = texts(other)
        if not found:
            authors = "\n".join("Copyright (c) " + author for author in package["authors"] or ["the authors of " + name])
            choice = re.split(r" OR |/", licence)
            if "Apache-2.0" in choice:
                found = [common("Apache-2.0")]
            elif "MIT" in choice:
                found = [authors + "\n\n" + read(OWN, "MIT.txt")]
            elif licence in ("MPL-2.0", "BSL-1.0"):
                found = [common(licence)]
            else:
                sys.exit("licences: {} {} has no text and is under {!r}".format(name, package["version"], licence))
        for text in found:
            yield name, text
        if licence.startswith("GPL-3.0"):
            yield name, read(OWN, "GPL-3.0.txt")
        if name == "webm-sys":
            yield "libwebm", read(OWN, "libwebm.txt")
        if name == "clipboard" and system == "windows":
            header = read(os.path.dirname(package["manifest_path"]), "src", "windows", "wf_cliprdr.c")
            yield "FreeRDP", re.search(r"/\*\*\n(.*?)\n \*/", header, re.DOTALL).group(1)
            yield "FreeRDP", common("Apache-2.0")


def native(triplet):
    for port in ("libsodium", "libvpx", "libyuv", "opus"):
        yield port, read(os.environ["VCPKG_ROOT"], "installed", triplet, "share", port, "copyright")
    yield "x86inc", read(OWN, "x86inc.txt")


def java():
    apache = read(ROOT, "libs", "arboard", "LICENSE-APACHE.txt")
    for line in read(ROOT, "flutter", "android", "java-libraries.txt").splitlines():
        if line and not line.startswith("#"):
            library = line.split(":")[1]
            own = os.path.join(OWN, library + ".txt")
            yield library, read(own) if os.path.exists(own) else apache


def collect(system, triplet):
    yield "RustDesk Hardened Fork", read(ROOT, "LICENCE")
    for name, text in rust(system):
        yield name, text
    for name, text in native(triplet):
        yield name, text
    if system == "linux":
        yield "xdotool", read(ROOT, "libs", "libxdo-sys-stub", "native", "COPYRIGHT")
    if system == "android":
        for name, text in java():
            yield name, text


def main():
    if sys.argv[1] == "check":
        with gzip.open(sys.argv[2], "rt", encoding="utf-8") as file:
            names = {name for block in file.read().split("\n" + SEPARATOR + "\n") for name in block.split("\n\n")[0].split("\n")}
        lacking = {"RustDesk Hardened Fork", "Rust standard library", "protobuf", "libsodium", "libvpx", "flutter", "skia"} - names
        if lacking:
            sys.exit("licences: {} has no texts of {}".format(sys.argv[2], ", ".join(sorted(lacking))))
        return
    # The same text once, with all names in front of it. Only the breaks of the lines may differ.
    blocks = {}
    for name, text in collect(*sys.argv[1:]):
        text = "\n".join(line.rstrip() for line in text.replace(SEPARATOR, SEPARATOR[1:]).splitlines()).strip("\n")
        blocks.setdefault(" ".join(text.split()), (text, set()))[1].add(name)
    parts = sorted("\n".join(sorted(names)) + "\n\n" + text for text, names in blocks.values())
    with open(os.path.join(ROOT, "flutter", "NOTICES"), "w", encoding="utf-8", newline="\n") as file:
        file.write(("\n" + SEPARATOR + "\n").join(parts))
    print("licences: {} texts of {} libraries, {} kB".format(
        len(blocks), len(set().union(*(names for _, names in blocks.values()))), sum(map(len, parts)) // 1000))


if __name__ == "__main__":
    main()
