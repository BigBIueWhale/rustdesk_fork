#!/usr/bin/env python3
"""Make room for one more build in a cache of the VM launcher: vm-artifact-cache.py CACHE DEVICE:INODE

An entry is called after the commit that it was built from. If the cache is full, the oldest entries go that a finished
build of this launcher has left and that no run holds. Whatever else is in the cache stays, and counts."""

import fcntl
import json
import os
import re
import stat
import sys

LIMIT = 16
MANIFESTS = {"linux-x86_64-peer": "peer-manifest.json", "linux-x86_64-flutter-app": "app-manifest.json"}
FOLDER = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC


def finished_build(entry, name):
    """The folder and the manifest of an entry of this launcher, or None: the manifest names the same commit."""
    folders = os.listdir(entry)
    if not re.fullmatch("[0-9a-f]{40}", name) or len(folders) != 1 or folders[0] not in MANIFESTS:
        return None
    folder, manifest = folders[0], MANIFESTS[folders[0]]
    try:
        with open(os.open(f"{folder}/{manifest}", os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC, dir_fd=entry)) as file:
            return (folder, manifest) if json.load(file)["context"]["source_commit"] == name else None
    except (OSError, ValueError, KeyError, TypeError):
        return None


def retire(cache, name):
    """Delete the entry of this name, unless a run holds it or another program has made it."""
    try:
        entry = os.open(name, FOLDER, dir_fd=cache)
    except OSError:
        return False
    try:
        # vm_artifact_hold in vm-transient-storage.sh takes the shared lock.
        fcntl.flock(entry, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if not os.path.samestat(os.fstat(entry), os.stat(name, dir_fd=cache, follow_symlinks=False)):
            return False
        if (found := finished_build(entry, name)) is None:
            return False
        folder, manifest = found
        # The manifest goes last, so that a deletion that was interrupted goes on the next time.
        for path, folders, files, inside in os.fwalk(folder, topdown=False, dir_fd=entry):
            os.fchmod(inside, 0o700)
            for file in files:
                if (path, file) != (folder, manifest):
                    os.unlink(file, dir_fd=inside)
            for child in folders:
                is_link = stat.S_ISLNK(os.stat(child, dir_fd=inside, follow_symlinks=False).st_mode)
                (os.unlink if is_link else os.rmdir)(child, dir_fd=inside)
        os.unlink(f"{folder}/{manifest}", dir_fd=entry)
        os.rmdir(folder, dir_fd=entry)
        os.rmdir(name, dir_fd=cache)
        return True
    except (BlockingIOError, FileNotFoundError):
        return False
    finally:
        os.close(entry)


def main():
    path, expected = sys.argv[1:]
    if os.geteuid() == 0 or os.path.realpath(path) != path:
        sys.exit("artifact cache requires an ordinary user and canonical path")
    cache = os.open(path, FOLDER)
    metadata = os.fstat(cache)
    if (f"{metadata.st_dev}:{metadata.st_ino}" != expected
            or (metadata.st_uid, metadata.st_gid, stat.S_IMODE(metadata.st_mode)) != (os.geteuid(), os.getegid(), 0o700)):
        sys.exit("artifact cache identity or ownership differs")
    entries = []
    for name in os.listdir(cache):
        try:
            entries.append((os.stat(name, dir_fd=cache, follow_symlinks=False).st_mtime_ns, name))
        except FileNotFoundError:
            pass
    left = len(entries)
    for _, name in sorted(entries):
        if left < LIMIT:
            break
        if retire(cache, name):
            print(f"artifact cache: the build of {name} made room for a new one", flush=True)
            left -= 1
    if left >= LIMIT:
        sys.exit(f"artifact cache is full: {left} builds in {path}, and runs hold them or other programs made them")


if __name__ == "__main__":
    main()
