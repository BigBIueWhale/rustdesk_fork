#!/usr/bin/env bash
#
# Keeps docs/NATIVE-CODEC-WATCH.md in step with the native libraries that this tree builds.
#
# Cargo/RustSec and Dart/OSV do not see vcpkg-built C/C++ libraries. This check fetches no advisory data and
# does not claim that no advisory applies. It fails when the manifest, the ports, the pins, the archive list and
# the ledger disagree about a package, version, source digest or patch, and while the ledger names an open advisory.
set -euo pipefail
cd "$(dirname "$0")/.."

exec /usr/bin/python3 -I -S - <<'PY'
import hashlib
import json
from pathlib import Path
import re
import sys

problems = []


def expect(condition, message):
    if not condition:
        problems.append(message)


pins = dict(re.findall(r'^([A-Z0-9_]+)="([^"]*)"', Path("scripts/pins.env").read_text(), re.M))
manifest = json.loads(Path("vcpkg.json").read_text())
ledger = Path("docs/NATIVE-CODEC-WATCH.md").read_text()
overlay = Path("res/vcpkg")
# Port: version, source SHA-512 and captured archive. libyuv is pinned by commit.
ports = {
    "libsodium": (pins["LIBSODIUM_VERSION"], pins["SHA512_LIBSODIUM_SOURCE"], f"libsodium-{pins['LIBSODIUM_VERSION']}.tar.gz"),
    "libvpx": (pins["LIBVPX_SOURCE_REF"].removeprefix("v"), pins["SHA512_LIBVPX_SOURCE"], f"libvpx-{pins['LIBVPX_SOURCE_REF']}.tar.gz"),
    "libyuv": (None, pins["SHA512_LIBYUV"], f"libyuv-{pins['LIBYUV_COMMIT']}.tar.gz"),
    "opus": (pins["OPUS_VERSION"], pins["SHA512_OPUS_SOURCE"], f"opus-v{pins['OPUS_VERSION']}.tar.gz"),
}

expect({entry["name"] for entry in manifest["dependencies"]} == set(ports), "vcpkg.json lists other packages than the pins")
expect({path.name for path in overlay.iterdir()} == set(ports), "res/vcpkg holds other ports than the pins")
expect(re.findall(r"^Package: (\S+)$", ledger, re.M) == sorted(ports), "the ledger covers other packages than the pins")
baseline = manifest["vcpkg-configuration"]["default-registry"]["baseline"]
expect(baseline == pins["VCPKG_BASELINE"], "vcpkg.json and pins.env name different baselines")
expect(f"VCPKG_BASELINE: {baseline}" in ledger, "the ledger names another baseline")

archives = {}
for line in (overlay / "libvpx/fixed-archive-acquisition-v1.txt").read_text().splitlines():
    name = line.split("|")[0]
    if not name.startswith("vcpkg-distfiles/windows-tools/"):
        archives[name.removeprefix("vcpkg-distfiles/")] = line
# online-fetch.sh captures libyuv from its Git commit, not from this list.
expect(set(archives) == {archive for name, (_, _, archive) in ports.items() if name != "libyuv"},
       "the acquisition list names other sources than the pins")
for path, pin in (("fixed-archive-acquisition-v1.txt", "SHA256_VCPKG_FIXED_ARCHIVE_ACQUISITION"),
                  ("windows-tools.sha512", "SHA256_LIBVPX_WINDOWS_TOOLS_MANIFEST")):
    expect(hashlib.sha256((overlay / "libvpx" / path).read_bytes()).hexdigest() == pins[pin], f"{path} differs from {pin}")

for name, (version, digest, archive) in ports.items():
    port = json.loads((overlay / name / "vcpkg.json").read_text())
    recipe = (overlay / name / "portfile.cmake").read_text()
    expect(port["name"] == name and version in (None, port["version"]), f"the {name} port has another version than its pin")
    expect(set(re.findall(r"SHA512 ([0-9a-f]{128})", recipe)) == {digest}, f"the {name} port has another source digest than its pin")
    expect(set(re.findall(r"\S+\.patch\b", recipe)) == {path.name for path in (overlay / name).glob("*.patch")},
           f"the {name} port does not apply exactly the patches it holds")
    expect(archive in recipe.replace("${VERSION}", port["version"]), f"the {name} port reads another archive than its pin")
    expect(not re.search(r"vcpkg_from_|URLS\s+\"?https?://", recipe), f"the {name} port can fetch its source from the network")
    expect(f"{name} version: {port['version']}" in ledger, f"the ledger names another {name} version")
    expect(f"{name} port-version: {port.get('port-version', 0)}" in ledger, f"the ledger names another {name} port version")
    expect(f"{name} SHA512: {digest}" in ledger, f"the ledger names another {name} source digest")
expect(f"LIBYUV_COMMIT: {pins['LIBYUV_COMMIT']}" in ledger, "the ledger names another libyuv commit than the pin")
expect(not re.search(r"\b(PENDING|TODO|TBD|OPEN ADVISORY)\b", ledger), "the ledger holds an open advisory or unfinished entry")

for problem in problems:
    print(f"native-codec-watch: FAIL: {problem}", file=sys.stderr)
if problems:
    sys.exit(1)
print(f"native-codec-watch: ok ports={','.join(ports)}; advisory freshness needs its own review")
PY
