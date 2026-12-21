#!/usr/bin/env python3
"""Write flutter/android/gradle/verification-metadata.xml from a Gradle cache.

Gradle can write that file itself, but then it records whatever it downloaded. This tool instead
checks every cached file in two independent ways, as R-B12 requires, and records them in `origin`:

  1. The digest that the repository publishes must match: SHA-256, or SHA-1 where it has no other.
  2. Something that the repository does not control must confirm the file: the publisher's detached
     signature, or else identical bytes at a separately operated mirror.

A file that the repository publishes no digest for needs the signature. Flutter publishes only the MD5
that Google Storage keeps for each object, so its engine files also need the mirror. The record names the
signing key but cannot say who owns it: anybody can publish a key under any name. Review the diff of
the output, and above all a key that is new for its group.

A file that fails either check, or has a bad signature, is an error, and then nothing is written.
Only digests, signatures, their keys and the mirror copies are downloaded. The cache is never changed.
"""

import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from xml.sax.saxutils import quoteattr

GOOGLE = "https://dl.google.com/dl/android/maven2"
CENTRAL = "https://repo.maven.apache.org/maven2"
PORTAL = "https://plugins.gradle.org/m2"
JITPACK = "https://jitpack.io"
JITPACK_MODULES = {("com.github.getActivity", "XXPermissions")}
FLUTTER = "https://storage.googleapis.com/download.flutter.io"
FLUTTER_MIRROR = "https://storage.flutter-io.cn/download.flutter.io"
KEYSERVER = "https://keyserver.ubuntu.com/pks/lookup?op=get&options=mr&search=0x"
# Each mirror is run by another operator than the repository that it copies.
MIRRORS = {GOOGLE: ("Aliyun", "https://maven.aliyun.com/repository/google"),
           CENTRAL: ("Google", "https://maven-central.storage-download.googleapis.com/maven2"),
           PORTAL: ("Aliyun", "https://maven.aliyun.com/repository/gradle-plugin"),
           JITPACK: ("Tencent", "https://mirrors.cloud.tencent.com/nexus/repository/maven-public")}
NAMES = {GOOGLE: "Google Maven", CENTRAL: "Maven Central", PORTAL: "Gradle plugin portal", JITPACK: "JitPack"}
SIDECAR_LIMIT = 64 * 1024
FILE_LIMIT = 256 * 1024 * 1024
LOCK = threading.Lock()
KEY_LOCKS = {}


def fetch(url, limit=SIDECAR_LIMIT):
    """Return the body, or None when the server says that there is no such file."""
    for attempt in range(5):
        try:
            request = urllib.request.Request(url, headers={"User-Agent": "gradle-dependency-check"})
            with urllib.request.urlopen(request, timeout=60) as response:
                if not response.geturl().startswith("https://"):
                    raise ValueError("redirect left HTTPS: " + url)
                body = response.read(limit + 1)
            if len(body) > limit:
                raise ValueError("response exceeds its bound: " + url)
            return body
        except urllib.error.HTTPError as error:
            if error.code in (403, 404):
                return None
            if attempt == 4:
                raise
        except (urllib.error.URLError, TimeoutError, ConnectionError):
            if attempt == 4:
                raise
        time.sleep(2 ** attempt)


def storage_md5(url):
    """Return the MD5 that Google Storage reports for an object."""
    request = urllib.request.Request(url, method="HEAD", headers={"User-Agent": "gradle-dependency-check"})
    with urllib.request.urlopen(request, timeout=60) as response:
        hashes = ",".join(response.headers.get_all("x-goog-hash") or ())
    match = re.search(r"md5=([A-Za-z0-9+/]{22}==)", hashes)
    return base64.b64decode(match.group(1)).hex() if match else None


def published(base, path, kind, length):
    body = fetch(f"{base}/{path}.{kind}")
    if body is None:
        return None
    match = re.match(rb"\s*([0-9a-fA-F]{%d})(?![0-9a-fA-F])" % length, body)
    return match.group(1).decode().lower() if match else None


def dearmor(text):
    """Return the bytes of the first ASCII-armored OpenPGP block."""
    match = re.search(rb"-----BEGIN PGP [A-Z ]+-----\r?\n(?:[^\r\n]+\r?\n)*\r?\n(.*?)\r?\n(?:=[^\r\n]*\r?\n)?-----END PGP",
                      text, re.S)
    if match is None:
        raise ValueError("no OpenPGP armor block")
    return base64.b64decode(b"".join(match.group(1).split()), validate=True)


def length(data, at):
    """Decode a new-format OpenPGP length; return it and the next offset."""
    if data[at] < 192:
        return data[at], at + 1
    if data[at] < 255:
        return ((data[at] - 192) << 8) + data[at + 1] + 192, at + 2
    return int.from_bytes(data[at + 1:at + 5], "big"), at + 5


def issuers(data):
    """Return the key fingerprints and IDs that the signature packets name."""
    found, at = [], 0
    while at < len(data):
        tag = data[at]
        if tag & 0x40:
            size, body = length(data, at + 1)
            kind = tag & 0x3F
        else:
            width = 1 << (tag & 3)
            size, body = int.from_bytes(data[at + 1:at + 1 + width], "big"), at + 1 + width
            kind = (tag >> 2) & 0xF
        packet, at = data[body:body + size], body + size
        if kind == 2 and packet[0] == 3:
            found.append(packet[7:15].hex().upper())
        if kind != 2 or packet[0] != 4:
            continue
        cursor = 4
        for _ in range(2):  # hashed, then unhashed subpackets
            end = cursor + 2 + int.from_bytes(packet[cursor:cursor + 2], "big")
            cursor += 2
            while cursor < end:
                size, start = length(packet, cursor)
                if packet[start] & 0x7F == 33:
                    found.insert(0, packet[start + 2:start + size].hex().upper())
                elif packet[start] & 0x7F == 16:
                    found.append(packet[start + 1:start + size].hex().upper())
                cursor = start + size
    return list(dict.fromkeys(found))


def key_file(work, key):
    """Fetch a signing key once and keep it as a binary keyring for gpgv."""
    target = work / "keys" / (key + ".gpg")
    with LOCK:
        lock = KEY_LOCKS.setdefault(key, threading.Lock())
    with lock:
        if not target.exists():
            armored = fetch(KEYSERVER + key, 8 * 1024 * 1024)
            if armored is None:
                return None
            target.write_bytes(dearmor(armored))
    return target


def signature(work, base, path, source):
    """Return the primary key whose signature over the cached file verifies, and why there is none."""
    armored = fetch(f"{base}/{path}.asc")
    if armored is None:
        return None, None
    missing = []
    asc = work / "asc" / (hashlib.sha256(path.encode()).hexdigest() + ".asc")
    asc.write_bytes(armored)
    for key in issuers(dearmor(armored)):
        ring = key_file(work, key)
        if ring is None:
            missing.append(key)
            continue
        result = subprocess.run(["/usr/bin/gpgv", "--homedir", str(work / "home"), "--status-fd", "1",
                                 "--keyring", str(ring), str(asc), str(source)],
                                capture_output=True, text=True, errors="replace")
        if re.search(r"^\[GNUPG:\] BADSIG", result.stdout, re.M):
            raise ValueError(f"the signature by {key} is bad")
        if re.search(r"^\[GNUPG:\] REVKEYSIG", result.stdout, re.M):
            missing.append(key + " (revoked)")
            continue
        valid = re.search(r"^\[GNUPG:\] VALIDSIG ([0-9A-F]{40}) .* ([0-9A-F]{40})$", result.stdout, re.M)
        if valid:
            return valid.group(2), None
        missing.append(key)
    return None, "no usable signing key: " + " ".join(missing)


def authenticate(work, group, name, version, source):
    data = source.read_bytes()
    sha256, sha1 = hashlib.sha256(data).hexdigest(), hashlib.sha1(data).hexdigest()
    path = f"{group.replace('.', '/')}/{name}/{version}/{source.name}"
    if group == "io.flutter":
        if storage_md5(f"{FLUTTER}/{path}") != hashlib.md5(data).hexdigest():
            return sha256, None, "Google Storage reports another MD5, or none"
        copy = fetch(f"{FLUTTER_MIRROR}/{path}", FILE_LIMIT)
        if copy is None or hashlib.sha256(copy).hexdigest() != sha256:
            return sha256, None, "the Flutter mirror does not confirm the file"
        return sha256, "mirror", "Google Storage MD5, same bytes at the China Flutter User Group's mirror"
    bases = [JITPACK] if (group, name) in JITPACK_MODULES else [GOOGLE, CENTRAL, PORTAL]
    refusals = []
    for base in bases:
        digest = None
        for kind, length_, expected in (("sha256", 64, sha256), ("sha1", 40, sha1)):
            value = published(base, path, kind, length_)
            if value is not None:
                digest = f"{NAMES[base]} SHA-{kind[3:]}" if value == expected else None
                if digest is None:
                    refusals.append(f"{NAMES[base]} publishes {kind} {value}")
                break
        if value is not None and digest is None:
            continue
        try:
            signer, unsigned = signature(work, base, path, source)
        except ValueError as error:
            refusals.append(f"{NAMES[base]}: {error}")
            continue
        if signer is not None:
            return sha256, "signature", f"{digest or NAMES[base]}, signature {signer}"
        if digest is None:
            continue
        operator, mirror = MIRRORS[base]
        copy = fetch(f"{mirror}/{path}", FILE_LIMIT)
        if copy is not None and hashlib.sha256(copy).hexdigest() == sha256:
            # The publisher names no SHA-256 for some files: then this one is ours, of bytes that two sources agree on.
            agreed = "same bytes" if digest.endswith("SHA-256") else "SHA-256 of identical bytes there and"
            return sha256, "mirror", f"{digest}, {agreed} at {operator}'s mirror" + (f", {unsigned}" if unsigned else "")
        refusals.append(f"{digest} matches, but neither a signature nor {operator}'s mirror confirms the file")
    return sha256, None, "; ".join(refusals) or "no repository publishes a digest or a verifiable signature"


def render(entries):
    lines = ['<?xml version="1.0" encoding="UTF-8"?>',
             "<!-- Written by scripts/authenticate-gradle-dependencies.py; `origin` says what each file was checked against. -->",
             '<verification-metadata xmlns="https://schema.gradle.org/dependency-verification"'
             ' xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"'
             ' xsi:schemaLocation="https://schema.gradle.org/dependency-verification'
             ' https://schema.gradle.org/dependency-verification/dependency-verification-1.3.xsd">',
             "   <configuration>", "      <verify-metadata>true</verify-metadata>",
             "      <verify-signatures>false</verify-signatures>", "   </configuration>", "   <components>"]
    for group, name, version in sorted({key[:3] for key in entries}):
        lines.append(f"      <component group={quoteattr(group)} name={quoteattr(name)} version={quoteattr(version)}>")
        for key in sorted(key for key in entries if key[:3] == (group, name, version)):
            sha256, origin = entries[key]
            lines += [f"         <artifact name={quoteattr(key[3])}>",
                      f"            <sha256 value={quoteattr(sha256)} origin={quoteattr(origin)}/>", "         </artifact>"]
        lines.append("      </component>")
    return "\n".join(lines + ["   </components>", "</verification-metadata>", ""])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--cache", type=Path, required=True, help="caches/modules-2/files-2.1 of a Gradle home")
    parser.add_argument("--work", type=Path, required=True, help="private directory for sidecars, keys and results")
    parser.add_argument("--pinned", nargs=4, action="append", default=[], metavar=("G:N:V", "FILE", "SHA256", "ORIGIN"),
                        help="a file that another reviewed pin or lock file already authenticates, and which one")
    parser.add_argument("--skip-group", action="append", default=[],
                        help="leave a group out of the output, which makes Gradle refuse it")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    for name in ("asc", "keys", "home"):
        (args.work / name).mkdir(mode=0o700, parents=True, exist_ok=True)
    results = args.work / "results.json"
    done = json.loads(results.read_text()) if results.exists() else {}
    files = sorted(path for path in args.cache.glob("*/*/*/*/*") if path.is_file() and not path.is_symlink()
                   and path.relative_to(args.cache).parts[0] not in args.skip_group)
    if not files:
        parser.error("the cache holds no files")

    def check(source):
        group, name, version = source.relative_to(args.cache).parts[:3]
        key = "|".join((group, name, version, source.name))
        sha256 = hashlib.sha256(source.read_bytes()).hexdigest()
        if key in done and done[key][0] == sha256 and done[key][1]:
            return key, done[key]
        return key, list(authenticate(args.work, group, name, version, source))

    failures, entries, counts = [], {}, {}
    with ThreadPoolExecutor(12) as pool:
        for number, (key, result) in enumerate(pool.map(check, files), 1):
            if key in entries and entries[key][0] != result[0]:
                failures.append((key, "the cache holds two different files with this name"))
            done[key] = result
            counts[result[1]] = counts.get(result[1], 0) + 1
            if result[1] is None:
                failures.append((key, result[2]))
            entries[key] = result
            if number % 200 == 0:
                results.write_text(json.dumps(done))
                print(f"checked {number} of {len(files)}", file=sys.stderr, flush=True)
    results.write_text(json.dumps(done))
    rendered = {tuple(key.split("|")): (value[0], value[2]) for key, value in entries.items() if value[1]}
    for coordinates, file, sha256, origin in args.pinned:
        group, name, version = coordinates.split(":")
        if hashlib.sha256(Path(file).read_bytes()).hexdigest() != sha256:
            failures.append((coordinates, "the pinned file differs from its SHA-256"))
        rendered[(group, name, version, Path(file).name)] = (sha256, origin)
    print("files", len(files), "by check", counts)
    for key, reason in failures:
        print("REFUSED", key, reason)
    if failures:
        sys.exit(1)
    args.output.write_text(render(rendered))


if __name__ == "__main__":
    main()
