#!/usr/bin/env python3
"""Print the digest of a Pub cache, or of a part of one: pub-cache-digest.py FOLDER

It covers every path, the rights, the contents, the targets of links and which files are the same file. scripts/pins.env has
the digest of the cache that belongs to flutter/pubspec.lock.
"""

import hashlib
import os
import stat
import sys


def digest(root):
    result, same = hashlib.sha256(), {}

    def add(kind, path, mode, content):
        result.update(b"\0".join([kind, os.fsencode(path), b"%o" % mode, content]) + b"\0")

    def walk(folder, relative):
        for entry in sorted(os.scandir(folder), key=lambda entry: os.fsencode(entry.name)):
            path = f"{relative}/{entry.name}" if relative else entry.name
            found = entry.stat(follow_symlinks=False)
            mode = stat.S_IMODE(found.st_mode)
            if entry.is_symlink():
                add(b"L", path, mode, os.fsencode(os.readlink(entry.path)))
            elif entry.is_dir():
                walk(entry.path, path)
            elif entry.is_file():
                with open(entry.path, "rb") as stream:
                    add(b"F", path, mode, hashlib.file_digest(stream, "sha256").digest())
                same.setdefault((found.st_dev, found.st_ino), (found.st_nlink, []))[1].append(path)
            else:
                sys.exit(f"pub-cache-digest: not a file, a folder or a link: {path}")
        # The folder itself may be writable while it is being filled.
        mode = stat.S_IMODE(os.lstat(folder).st_mode)
        add(b"D", relative or ".", mode if relative else mode & ~0o200, b"")

    walk(root, "")
    for links, paths in same.values():
        if links != len(paths):
            sys.exit(f"pub-cache-digest: this file is also outside of the folder: {paths[0]}")
        if links > 1:
            add(b"H", "\0".join(sorted(paths)), links, b"")
    return result.hexdigest()


if __name__ == "__main__":
    if len(sys.argv) != 2 or not os.path.isdir(sys.argv[1]):
        sys.exit(__doc__)
    print(digest(sys.argv[1]))
