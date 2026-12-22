#!/usr/bin/env python3
"""Refuse Windows programs that would not start on a fresh Windows, and print which DLLs they load.

    scripts/windows-imports.py DIRECTORY    every .exe and .dll in it

We link the Visual C++ runtime into each file (.cargo/config.toml, flutter/windows/CMakeLists.txt), because Windows does not
have it. The editions "N" lack Media Foundation: the camera may ask for it at run time, but no file may need it to start.
"""

import pathlib
import re
import struct
import sys

LACKING = re.compile(r"(vcruntime|msvcp|msvcr|concrt|vccorlib|vcomp|mfc|vcamp)\d.*|ucrtbased\.dll|(mf|mfplat|mfreadwrite|mfcore|evr|wmvcore)\.dll")


def imports(path):
    """The names in the table of imports, and in that of the DLLs that are loaded when they are used."""
    data = path.read_bytes()
    header = struct.unpack_from("<I", data, 60)[0]
    if data[:2] != b"MZ" or data[header:header + 4] != b"PE\0\0":
        sys.exit(f"windows-imports: {path} is not a program")
    sections, optional_size = struct.unpack_from("<H", data, header + 6)[0], struct.unpack_from("<H", data, header + 20)[0]
    optional = header + 24
    tables = optional + (112 if struct.unpack_from("<H", data, optional)[0] == 0x20B else 96)
    ranges = [struct.unpack_from("<IIII", data, optional + optional_size + 40 * index + 8) for index in range(sections)]

    def offset(address):
        for virtual_size, start, size, position in ranges:
            if start <= address < start + max(virtual_size, size):
                return address - start + position
        sys.exit(f"windows-imports: {path} points outside of itself")

    for table, entry_size, name in ((1, 20, 12), (13, 32, 4)):
        address = struct.unpack_from("<I", data, tables + 8 * table)[0]
        entry = offset(address) if address else None
        while entry is not None and struct.unpack_from("<I", data, entry + name)[0]:
            text = offset(struct.unpack_from("<I", data, entry + name)[0])
            yield data[text:data.index(0, text)].decode("ascii").lower()
            entry += entry_size


def main():
    files = sorted(path for path in pathlib.Path(sys.argv[1]).rglob("*") if path.suffix.lower() in (".exe", ".dll"))
    loaded = {path.name: set(imports(path)) for path in files}
    if not any("kernel32.dll" in names for names in loaded.values()):
        sys.exit("windows-imports: there are no programs, or their tables cannot be read")
    print("windows-imports: Windows has to have", *sorted(set().union(*loaded.values()) - {name.lower() for name in loaded}))
    for name, names in loaded.items():
        if bad := sorted(filter(LACKING.fullmatch, names)):
            sys.exit(f"windows-imports: {name} does not start on every Windows, it needs {', '.join(bad)}")


if __name__ == "__main__":
    main()
