#!/usr/bin/python3 -I
"""Say whether two Android apps are the same but for their signature: compare-apps.py PUBLISHED.apk YOURS.apk

Whoever builds the published app himself has another key, so the whole files differ. The signature is what lies between the last
file and the directory of the archive, and META-INF/MANIFEST.MF with the lists and signatures beside it. Everything else has to be
equal: every file with its name, its order, its bytes as they are stored and its entry in the directory. Whatever belongs to
none of this may only be zeros, with which the signer fills up.
"""

import re
import struct
import sys
import zipfile

SIGNATURE = re.compile(r"META-INF/(MANIFEST\.MF|[^/]+\.(SF|RSA|DSA|EC))")


def content(path):
    with open(path, "rb") as stream:
        data = stream.read()
    files, end = [], 0
    with zipfile.ZipFile(path) as archive:
        for entry in sorted(archive.infolist(), key=lambda entry: entry.header_offset):
            start = entry.header_offset
            if start < end or any(data[end:start]) or data[start:start + 4] != b"PK\3\4" or entry.flag_bits & 8:
                sys.exit(f"{path}: there is something before {entry.filename} that belongs to no file")
            begin = start + 30 + sum(struct.unpack("<HH", data[start + 26:start + 30]))
            end = begin + entry.compress_size
            if not SIGNATURE.fullmatch(entry.filename):
                files.append((entry.filename, data[start + 4:start + 26], entry.external_attr, entry.create_system, entry.comment,
                              data[begin:end]))
        # The signing block ends with its length, which does not count the same number at its beginning, and a fixed word.
        between = data[end:archive.start_dir]
        if between[-16:] == b"APK Sig Block 42":
            between = between[:-8 - int.from_bytes(between[-24:-16], "little")]
        if any(between) or data[-22:-18] != b"PK\5\6":
            sys.exit(f"{path}: there is something after the last file that is no signature")
    return files


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    first, second = map(content, sys.argv[1:])
    if first == second:
        print(f"equal but for the signature: {len(first)} files")
        return
    one, two = ({file[0]: file for file in files} for files in (first, second))
    names = [name for name in {**one, **two} if one.get(name) != two.get(name)]
    sys.exit("\n".join(["not equal:", *(names or ["the order of the files"])]))


if __name__ == "__main__":
    main()
