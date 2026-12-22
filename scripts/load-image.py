#!/usr/bin/env python3
"""Load an image into the Docker of a VM, if its archive has the pinned SHA-256: load-image.py ARCHIVE SHA256 IMAGE_ID"""

import hashlib
import os
import subprocess
import sys


def main():
    archive, pinned, image = sys.argv[1:]
    # Docker reads the same open file as the check.
    with open(archive, "rb", buffering=0) as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != pinned:
            sys.exit(f"load-image: {archive} differs from its pin")
        os.lseek(stream.fileno(), 0, os.SEEK_SET)
        subprocess.run(["docker", "load", "--quiet"], stdin=stream, stdout=subprocess.DEVNULL, check=True)
    found = subprocess.run(["docker", "image", "inspect", "--format", "{{.Id}}", image], stdout=subprocess.PIPE, text=True)
    if found.stdout.strip() != image:
        sys.exit(f"load-image: {archive} does not contain the image {image}")


if __name__ == "__main__":
    main()
