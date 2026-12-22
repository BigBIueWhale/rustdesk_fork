#!/usr/bin/env python3
"""Print the package identity that FORK_VERSION defines (docs/VERSIONING.md).

FORK_VERSION holds "<major>.<minor>.<patch>-hardened.<counter>". Each package manager orders versions by
its own rules, so each gets a number that grows with (major, minor, patch, counter). A later release is
then an update of every earlier one on every platform.
"""

import re
import sys
from pathlib import Path

FORK_VERSION = re.compile(
    r"([1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)-hardened\.([1-9][0-9]*)"
)
# The largest components that fit every encoding below. Windows Installer allows 65535 in the third
# field of ProductVersion, and Android allows a versionCode of 2100000000.
LIMITS = (("major", 20), ("minor", 99), ("patch", 64), ("counter", 999))
# Flutter adds 1000 * ABI to the versionCode of a split APK. These are the ABIs this fork builds.
ANDROID_ABIS = {"arm64-v8a": 2, "x86_64": 4}


def identity(fork_version):
    match = FORK_VERSION.fullmatch(fork_version)
    if match is None:
        raise ValueError("FORK_VERSION is not <major>.<minor>.<patch>-hardened.<counter>")
    components = [int(value) for value in match.groups()]
    for (name, limit), value in zip(LIMITS, components):
        if value > limit:
            raise ValueError(f"FORK_VERSION {name} {value} exceeds {limit}")
    major, minor, patch, counter = components

    # major, minor, patch (two digits each), ABI (one digit, left 0 here), counter (three digits).
    android_version_code = (major * 10000 + minor * 100 + patch) * 10000 + counter
    values = {
        "fork_version": fork_version,
        "base_version": f"{major}.{minor}.{patch}",
        # "hardened.<counter>" is the Debian revision, and any revision sorts after none.
        "debian_version": fork_version,
        # Windows Installer ignores a fourth field, so the counter shares the third with the patch.
        "msi_version": f"{major}.{minor}.{patch * 1000 + counter}",
        "android_version_code": str(android_version_code),
    }
    for abi, number in ANDROID_ABIS.items():
        values[f"android_version_code:{abi}"] = str(android_version_code + number * 1000)
    return values


def load(root):
    path = Path(root) / "FORK_VERSION"
    if path.is_symlink() or not path.is_file():
        raise ValueError("FORK_VERSION is not a regular file")
    contents = path.read_bytes().decode("ascii")
    if not contents.endswith("\n"):
        raise ValueError("FORK_VERSION does not end in a newline")
    return identity(contents[:-1])


def main():
    try:
        values = load(Path(__file__).resolve().parent.parent)
    except (OSError, ValueError) as error:
        sys.exit(f"package-identity: {error}")
    if len(sys.argv) != 2 or sys.argv[1] not in values:
        sys.exit(f"usage: package-identity.py {{{'|'.join(values)}}}")
    print(values[sys.argv[1]])


if __name__ == "__main__":
    main()
