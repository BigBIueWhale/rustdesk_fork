#!/usr/bin/env python3
"""The pinned offline layout of the Visual Studio 2022 Build Tools (R-B12, requirements.html §12.2).

`resolve` reads one captured catalog and prints the manifest: every file of the layout with its size,
SHA-256 and URL. A maintainer runs it to move to another release and reviews the difference; the result
is scripts/windows-vs-layout.tsv. The digests come from the catalog. The sizes come from the server,
because the catalog gives the size that many files had before they were signed.

`acquire` downloads the files of the manifest, checks each one, and writes them as one archive whose
bytes depend on nothing but the manifest and the certificates that it adds.
"""

from __future__ import annotations

import argparse
import base64
import collections
import hashlib
import io
import json
import os
from pathlib import Path
import re
import sys
import tarfile
import urllib.error
import urllib.parse
import urllib.request

HOST = "download.visualstudio.microsoft.com"
PRODUCT = "Microsoft.VisualStudio.Product.BuildTools"
# Everything that the build uses, by name. Recommended components stay out: they add a second Windows
# SDK, which CMake would prefer, and a second vcpkg.
COMPONENTS = (
    "Microsoft.VisualStudio.Workload.VCTools",
    "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
    "Microsoft.VisualStudio.Component.VC.CMake.Project",
    "Microsoft.VisualStudio.Component.Windows11SDK.22621",
)
BOOTSTRAPPER = "vs_BuildTools.exe"
INSTALLER = "vs_installer.opc"
CHANNEL = "ChannelManifest.json"
CATALOG = "Catalog.json"
CERTIFICATES = Path(__file__).resolve().parent / "windows-vs-layout-intermediates.pem"
MAX_FILES = 4096
MAX_FILE_BYTES = 1_000_000_000
MAX_TOTAL_BYTES = 6_000_000_000
CHUNK = 1024 * 1024
TIMEOUT_SECONDS = 120


class LayoutError(RuntimeError):
    pass


Row = collections.namedtuple("Row", "path size sha256 url")


def fail(message: str) -> None:
    raise LayoutError(message)


def check_path(path: str) -> str:
    parts = path.split("/")
    # Setup runs from C:\vslayout, and Windows limits a path to 259 characters.
    if not 1 <= len(parts) <= 4 or len(path) > 220:
        fail(f"layout path is empty, too deep or too long: {path!r}")
    for part in parts:
        if not re.fullmatch(r"[A-Za-z0-9_+,=.~() -]+", part) or part.strip(". ") != part:
            fail(f"layout path has an unsafe component: {path!r}")
    return path


def check_url(url: str) -> str:
    parsed = urllib.parse.urlsplit(url)
    if (
        parsed.scheme != "https"
        or parsed.netloc != HOST
        or parsed.query
        or parsed.fragment
        or not re.fullmatch(r"/download/pr/[A-Za-z0-9_+,=.~()%/-]+", parsed.path)
    ):
        fail(f"layout URL is not a plain HTTPS file of {HOST}: {url!r}")
    return url


def check_row(row: Row) -> Row:
    check_path(row.path)
    check_url(row.url)
    if not 0 < row.size <= MAX_FILE_BYTES:
        fail(f"layout file has an invalid size: {row.path}")
    if not re.fullmatch(r"[0-9a-f]{64}", row.sha256):
        fail(f"layout file has a malformed SHA-256: {row.path}")
    return row


def check_rows(rows: list[Row]) -> list[Row]:
    if not 0 < len(rows) <= MAX_FILES or sum(row.size for row in rows) > MAX_TOTAL_BYTES:
        fail("the layout manifest is empty or too large")
    paths = [check_row(row).path for row in rows]
    if paths != sorted(paths):
        fail("the layout manifest is not sorted")
    # Windows does not distinguish case.
    if len({path.lower() for path in paths} | set(own_files())) != len(paths) + len(own_files()):
        fail("the layout manifest names a file twice")
    if not {BOOTSTRAPPER, INSTALLER, CHANNEL, CATALOG} <= set(paths):
        fail("the layout manifest lacks the bootstrapper, the installer or a manifest")
    return rows


def read_manifest(path: str) -> list[Row]:
    rows = []
    with open(path, encoding="ascii", newline="") as handle:
        for line in handle:
            if line.startswith("#"):
                continue
            fields = line.removesuffix("\n").split("\t")
            if len(fields) != 4 or not re.fullmatch(r"[1-9][0-9]*", fields[1]):
                fail(f"malformed layout manifest line: {line!r}")
            rows.append(Row(fields[0], int(fields[1]), fields[2], fields[3]))
    return check_rows(rows)


def attribute(package: dict, name: str) -> str:
    return package.get(name, "neutral").lower()


def suits(package: dict) -> bool:
    """Whether setup installs this package on an x64 host with an English system.

    The Build Tools are an x86 product, so setup takes the x86 variant of what follows the product's architecture.
    """
    return (
        attribute(package, "chip") in ("neutral", "x64", "x86")
        and attribute(package, "language") in ("neutral", "en-us")
        and attribute(package, "productArch") in ("neutral", "x86")
    )


def directory(package: dict) -> str:
    """The directory of a package in a layout. Setup looks the package up under this name."""
    name = f"{package['id']},version={package['version']}"
    for key in ("chip", "language", "productArch", "machineArch"):
        if key in package:
            name += f",{key.lower()}={package[key]}"
    return name


def closure(packages: list[dict]) -> list[dict]:
    by_id = collections.defaultdict(list)
    for package in packages:
        by_id[package["id"].lower()].append(package)
    for root in (PRODUCT, *COMPONENTS):
        if not any(suits(package) for package in by_id[root.lower()]):
            fail(f"the catalog has no usable package {root}")
    pending = [(root.lower(), None, None) for root in (PRODUCT, *COMPONENTS)]
    seen = set()
    selected = {}
    while pending:
        name, chip, machine = wanted = pending.pop()
        if wanted in seen:
            continue
        seen.add(wanted)
        for package in by_id.get(name, ()):
            if not suits(package) or chip not in (None, attribute(package, "chip")):
                continue
            if attribute(package, "machineArch") not in ((machine,) if machine else ("neutral", "x64")):
                continue
            selected[directory(package).lower()] = package
            for dependency, detail in (package.get("dependencies") or {}).items():
                chip_of, machine_of = None, None
                if isinstance(detail, dict):
                    if detail.get("type") in ("Optional", "Recommended"):
                        continue
                    if detail.get("when") and PRODUCT not in detail["when"]:
                        continue
                    chip_of, machine_of = (detail[key].lower() if key in detail else None for key in ("chip", "machineArch"))
                    dependency = detail.get("id", dependency)
                pending.append((dependency.lower(), chip_of, machine_of))
    return list(selected.values())


def served_size(url: str) -> int:
    with open_url(check_url(url), "HEAD") as response:
        return int(response.headers["Content-Length"])


def resolve(arguments: argparse.Namespace) -> None:
    rows = []
    for path, source, url in (
        (BOOTSTRAPPER, arguments.bootstrapper, arguments.bootstrapper_url),
        (INSTALLER, arguments.installer, arguments.installer_url),
        (CHANNEL, arguments.channel, arguments.channel_url),
        (CATALOG, arguments.catalog, arguments.catalog_url),
    ):
        with open(source, "rb") as handle:
            data = handle.read()
        rows.append(Row(path, len(data), hashlib.sha256(data).hexdigest(), url))
    with open(arguments.catalog, encoding="utf-8-sig") as handle:
        catalog = json.load(handle)
    for package in closure(catalog["packages"]):
        for payload in package.get("payloads", ()):
            name = payload["fileName"].replace("\\", "/")
            url = payload["url"]
            rows.append(Row(f"{directory(package)}/{name}", served_size(url), payload["sha256"].lower(), url))
    rows = check_rows(sorted(rows))
    print(f"# Visual Studio Build Tools {catalog['info']['productDisplayVersion']}: path, size, SHA-256, URL.")
    print("# Written by scripts/windows-vs-layout.py resolve; do not edit.")
    for row in rows:
        print("\t".join(map(str, row)))


def own_files() -> dict[str, bytes]:
    """The certificates that setup would otherwise fetch from the network, one in each file."""
    blocks = re.findall("-----BEGIN CERTIFICATE-----(.*?)-----END", CERTIFICATES.read_text(encoding="ascii"), re.S)
    return {f"certificate-{number}.cer": base64.b64decode(block) for number, block in enumerate(blocks, 1)}


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, response, code, message, headers, url):
        raise urllib.error.HTTPError(request.full_url, code, "redirects are not admitted", headers, response)


def open_url(url: str, method: str = "GET"):
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    request = urllib.request.Request(
        url, method=method, headers={"Accept-Encoding": "identity", "User-Agent": "vs-layout-acquisition/1"}
    )
    return opener.open(request, timeout=TIMEOUT_SECONDS)


class CheckedReader:
    """Passes a response on and fails at its end unless it is exactly the pinned file."""

    def __init__(self, response, row: Row) -> None:
        self.response = response
        self.row = row
        self.left = row.size
        self.digest = hashlib.sha256()

    def read(self, size: int = -1) -> bytes:
        size = min(CHUNK if size < 0 else size, self.left)
        data = b""
        while len(data) < size:
            part = self.response.read(size - len(data))
            if not part:
                fail(f"download ended early: {self.row.path}")
            data += part
        self.left -= size
        self.digest.update(data)
        return data

    def finish(self) -> None:
        if self.left or self.response.read(1) or self.digest.hexdigest() != self.row.sha256:
            fail(f"download differs from the manifest: {self.row.path}")


def add_file(archive: tarfile.TarFile, path: str, size: int, reader) -> None:
    entry = tarfile.TarInfo(path)
    entry.size = size
    entry.mode = 0o644
    archive.addfile(entry, reader)


def write_archive(rows: list[Row], output, opened) -> None:
    with tarfile.open(fileobj=output, mode="w|", format=tarfile.PAX_FORMAT) as archive:
        for path, data in own_files().items():
            add_file(archive, path, len(data), io.BytesIO(data))
        for row in rows:
            with opened(row.url) as source:
                reader = CheckedReader(source, row)
                add_file(archive, row.path, row.size, reader)
                reader.finish()


def acquire(arguments: argparse.Namespace) -> None:
    rows = read_manifest(arguments.manifest)
    descriptor = os.open(arguments.output, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
    with os.fdopen(descriptor, "wb") as output:
        write_archive(rows, output, open_url)
        output.flush()
        os.fchmod(output.fileno(), 0o400)
        os.fsync(output.fileno())
    print(f"VS_LAYOUT_ACQUIRED files={len(rows)} bytes={sum(row.size for row in rows)}")


def self_test() -> None:
    url = f"https://{HOST}/download/pr/x/"
    files = {name: name.encode("ascii") * 3 for name in (BOOTSTRAPPER, INSTALLER, CHANNEL, CATALOG)}
    files["A,version=1,chip=x64/payload.vsix"] = b"payload"

    def row(path: str, data: bytes) -> Row:
        return Row(path, len(data), hashlib.sha256(data).hexdigest(), url + hashlib.sha256(path.encode()).hexdigest())

    rows = check_rows(sorted(row(path, data) for path, data in files.items()))
    served = {entry.url: files[entry.path] for entry in rows}

    def refuses(action) -> None:
        try:
            action()
        except LayoutError:
            return
        fail("self-test: a wrong input was accepted")

    archives = []
    for _ in range(2):
        output = io.BytesIO()
        write_archive(rows, output, lambda wanted: io.BytesIO(served[wanted]))
        archives.append(output.getvalue())
    if archives[0] != archives[1]:
        fail("self-test: the archive is not reproducible")
    with tarfile.open(fileobj=io.BytesIO(archives[0])) as archive:
        if {entry.name: archive.extractfile(entry).read() for entry in archive} != {**files, **own_files()}:
            fail("self-test: the archive differs from its files")
    for wrong in (b"payloae", b"payloa", b"payload+"):
        bad = {**served, rows[0].url: wrong}
        refuses(lambda: write_archive(rows, io.BytesIO(), lambda wanted: io.BytesIO(bad[wanted])))
    first = rows[0]
    for wrong in (
        first._replace(path="../" + first.path),
        first._replace(path="a/./b"),
        first._replace(path="a:b"),
        first._replace(url=first.url.replace("https", "http")),
        first._replace(url=first.url.replace(HOST, "example.invalid")),
        first._replace(url=first.url + "?x"),
        first._replace(size=0),
        first._replace(sha256=first.sha256.upper()),
    ):
        refuses(lambda: check_row(wrong))
    refuses(lambda: check_rows(rows[1:] + rows[:1]))
    refuses(lambda: check_rows(rows[:1] + rows))
    refuses(lambda: check_rows([entry for entry in rows if entry.path != CATALOG]))

    def package(name: str, **values) -> dict:
        return {"id": name, "version": "1", **values}

    chosen = {
        directory(entry)
        for entry in closure(
            [
                package(PRODUCT, dependencies={"Always": "1", "Extra": {"type": "Optional"}}),
                *(package(name) for name in COMPONENTS[1:]),
                package(
                    COMPONENTS[0],
                    dependencies={
                        "Both": {"chip": "x64"},
                        "Advice": {"type": "Recommended"},
                        "Other": {"when": ["Microsoft.VisualStudio.Product.Community"]},
                    },
                ),
                package("always", chip="x64", productArch="x86"),
                package("always", chip="x64", productArch="x64"),
                package("Always", chip="arm64"),
                package("Always", chip="x64", language="de-DE"),
                package("Both", chip="x64"),
                package("Both", chip="x86"),
                *(package(name) for name in ("Extra", "Advice", "Other")),
            ]
        )
    }
    if chosen != {
        *(f"{name},version=1" for name in (PRODUCT, *COMPONENTS)),
        "always,version=1,chip=x64,productarch=x86",
        "Both,version=1,chip=x64",
    }:
        fail(f"self-test: the package selection differs: {sorted(chosen)}")
    print("VS_LAYOUT_SELF_TEST=pass")


def main() -> int:
    parser = argparse.ArgumentParser(allow_abbrev=False)
    commands = parser.add_subparsers(dest="command", required=True)
    command = commands.add_parser("resolve", allow_abbrev=False)
    for name in ("bootstrapper", "installer", "channel", "catalog"):
        command.add_argument(f"--{name}", required=True)
        command.add_argument(f"--{name}-url", required=True)
    command.set_defaults(run=resolve)
    command = commands.add_parser("acquire", allow_abbrev=False)
    command.add_argument("--manifest", required=True)
    command.add_argument("--output", required=True)
    command.set_defaults(run=acquire)
    commands.add_parser("self-test", allow_abbrev=False).set_defaults(run=lambda _: self_test())
    arguments = parser.parse_args()
    try:
        arguments.run(arguments)
    except (LayoutError, OSError, ValueError, KeyError) as error:
        print(f"windows-vs-layout: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
