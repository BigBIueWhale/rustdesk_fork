#!/usr/bin/env python3
"""Check that a finished librustdesk carries the native libraries of this build, and no others.

usage: verify-native-libraries.py LIBRARY ARCHIVES

LIBRARY is the finished ELF or PE file, ARCHIVES the directory of the static libraries that the build linked. The
check reads the finished file itself and fails unless
- it names no libvpx, libyuv, libopus or libsodium among the libraries that it loads at run time,
- it holds both messages of the decoder limit, which only the libvpx port in res/vcpkg contains, and
- it holds the machine code of one function of each other library, as compiled into the static library.

The linker copies a function and changes only the instructions that its relocations name; those are not compared.
Stripping removes names, not code, and the names are read from the static library. Version texts would prove nothing:
libyuv has none, and nothing reads those of libsodium and opus, so the linker leaves them out.
"""

import re
import sys
from pathlib import Path
from struct import unpack_from

FOREIGN = re.compile(r"vpx|yuv|opus|sodium", re.IGNORECASE)
LIMIT_MESSAGES = (b"Frame size beyond the allowed number of pixels\0",
                  b"Dimensions of %dx%d beyond allowed %d pixels.\0")
# The application calls each of these on every platform, from Rust or from another object file. So the linker must
# keep it, and no compiler can have merged its only copy into a caller. The file names are those of Unix and Windows.
FUNCTIONS = (("libsodium.a", "libsodium.lib", "argon2_fill_segment_ref"),
             ("libyuv.a", "yuv.lib", "ARGBToI420"),
             ("libopus.a", "opus.lib", "silk_Decode"))
ELF_X86_64, ELF_AARCH64, PE_X86_64 = 62, 183, 0x8664


def text(data, offset):
    return data[offset:data.index(b"\0", offset)].decode("ascii")


def elf_image(data):
    """The machine, the libraries it loads, and its loaded and its executable parts."""
    table, (size, count) = unpack_from("<Q", data, 32)[0], unpack_from("<HH", data, 54)
    segments = [unpack_from("<IIQQQQ", data, table + index * size) for index in range(count)]
    loaded = [segment for segment in segments if segment[0] == 1]
    dynamic, = [segment for segment in segments if segment[0] == 2]
    entries = []
    for offset in range(dynamic[2], dynamic[2] + dynamic[5], 16):
        entries.append(unpack_from("<QQ", data, offset))
        if entries[-1][0] == 0:
            break
    strings, = [value for tag, value in entries if tag == 5]
    names, = [strings - address + offset for _, _, offset, address, _, length in loaded
              if address <= strings < address + length]
    return (unpack_from("<H", data, 18)[0], [text(data, names + value) for tag, value in entries if tag == 1],
            [data[segment[2]:segment[2] + segment[5]] for segment in loaded],
            [data[segment[2]:segment[2] + segment[5]] for segment in loaded if segment[1] & 1])


def pe_image(data):
    header = unpack_from("<I", data, 60)[0]
    machine, count = unpack_from("<HH", data, header + 4)
    optional = header + 24
    if data[header:header + 4] != b"PE\0\0" or unpack_from("<H", data, optional)[0] != 0x20B:
        sys.exit("not a 64-bit PE file")
    table = optional + unpack_from("<H", data, header + 20)[0]
    sections = [unpack_from("<IIIIIIHHI", data, table + index * 40 + 8) for index in range(count)]

    def offset(address):
        found, = [address - start + raw for _, start, length, raw, _, _, _, _, _ in sections
                  if start <= address < start + length]
        return found

    names = []
    # The import directory and the one for libraries loaded on first use, with the place of the name in their entries.
    for directory, size, name in ((1, 20, 12), (13, 32, 4)):
        entry = unpack_from("<I", data, optional + 112 + directory * 8)[0]
        entry = entry and offset(entry)
        while entry and unpack_from("<I", data, entry + name)[0]:
            names.append(text(data, offset(unpack_from("<I", data, entry + name)[0])))
            entry += size
    parts = [(section[8], data[section[3]:section[3] + section[2]]) for section in sections]
    return machine, names, [part for _, part in parts], [part for flags, part in parts if flags & 0x20000000]


def archive_members(data):
    if data[:8] != b"!<arch>\n":
        sys.exit("not a static library")
    offset = 8
    while offset < len(data):
        size = int(data[offset + 48:offset + 58])
        yield data[offset + 60:offset + 60 + size]
        offset += 60 + size + size % 2


def elf_functions(data, wanted):
    """The code of each function of that name, and the ranges in it that the linker may change."""
    table, (size, count) = unpack_from("<Q", data, 40)[0], unpack_from("<HH", data, 58)
    sections = [unpack_from("<IIQQQQIIQQ", data, table + index * size) for index in range(count)]
    for _, kind, _, _, symbols, length, link, _, _, _ in sections:
        if kind != 2:
            continue
        for symbol in range(symbols, symbols + length, 24):
            name, info, _, section, start, extent = unpack_from("<IBBHQQ", data, symbol)
            if info & 15 != 2 or section == 0 or text(data, sections[link][4] + name) != wanted:
                continue
            code = sections[section][4] + start
            changed = []
            for _, kind, _, _, relocations, length, _, target, _, _ in sections:
                if kind == 4 and target == section:
                    for relocation in range(relocations, relocations + length, 24):
                        place, detail = unpack_from("<QQ", data, relocation)
                        # The types of eight bytes: R_X86_64_64, PC64 and GOTOFF64, and R_AARCH64_ABS64 and PREL64.
                        changed.append((place - start, 8 if detail & 0xFFFFFFFF in (1, 24, 25, 257, 260) else 4))
            yield data[code:code + extent], changed


def coff_functions(data, wanted):
    count, _, symbols, symbol_count = unpack_from("<HIII", data, 2)
    names, functions, symbol = symbols + symbol_count * 18, [], 0
    while symbol < symbol_count:
        entry = symbols + symbol * 18
        zero, name = unpack_from("<II", data, entry)
        start, section, kind, _, extra = unpack_from("<IhHBB", data, entry + 8)
        if section > 0 and kind == 0x20:
            functions.append((section, start, data[entry:entry + 8].rstrip(b"\0").decode("ascii")
                              if zero else text(data, names + name)))
        symbol += 1 + extra
    for section, start, name in functions:
        if name != wanted:
            continue
        size, raw, relocations, _, relocation_count = unpack_from("<IIIIH", data, 20 + (section - 1) * 40 + 16)
        # COFF does not record a function's size. It ends where the next one starts, or with its section.
        end = min([other for part, other, _ in functions if part == section and other > start] + [size])
        changed = []
        for index in range(relocation_count):
            place, _, kind = unpack_from("<IIH", data, relocations + index * 10)
            changed.append((place - start, 8 if kind == 1 else 4))
        yield data[raw + start:raw + end], changed


def function_pattern(archive, wanted, machine):
    """An expression for the only function of that name in a static library, with the relocated bytes left open."""
    found = []
    for member in archive_members(archive.read_bytes()):
        if member[:4] == b"\x7fELF" and unpack_from("<H", member, 18)[0] == machine:
            found += elf_functions(member, wanted)
        elif machine == PE_X86_64 and member[:2] == b"\x64\x86":
            found += coff_functions(member, wanted)
    if len(found) != 1:
        sys.exit(f"{archive} holds the machine code of {wanted} {len(found)} times, not once")
    code, changed = found[0]
    compared = [True] * len(code)
    for place, size in changed:
        # On x86-64 the linker may also rewrite the opcode, which takes up to three bytes before the address.
        for index in range(max(0, place - (0 if machine == ELF_AARCH64 else 3)), min(len(code), place + size)):
            compared[index] = False
    if sum(compared) < 128:
        sys.exit(f"{wanted} in {archive} has only {sum(compared)} bytes to compare")
    return re.compile(b"".join(re.escape(code[index:index + 1]) if same else b"."
                               for index, same in enumerate(compared)), re.DOTALL)


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    library, archives = Path(sys.argv[1]), Path(sys.argv[2])
    data = library.read_bytes()
    machine, needed, loaded, executable = elf_image(data) if data[:5] == b"\x7fELF\2" else pe_image(data)
    if machine not in (ELF_X86_64, ELF_AARCH64, PE_X86_64):
        sys.exit(f"{library} is for an unknown machine: {machine}")
    foreign = [name for name in needed if FOREIGN.search(name)]
    # A library that loads nothing at all was not read correctly.
    if foreign or not needed:
        sys.exit(f"{library} must contain its native libraries, but loads {foreign or 'nothing'}")
    for message in LIMIT_MESSAGES:
        if not any(message in part for part in loaded):
            sys.exit(f"{library} lacks the decoder limit of the pinned libvpx: {message[:-1].decode('ascii')!r}")
    for unix, windows, wanted in FUNCTIONS:
        archive = archives / (windows if machine == PE_X86_64 else unix)
        pattern = function_pattern(archive, wanted, machine)
        if not any(pattern.search(part) for part in executable):
            sys.exit(f"{library} does not contain {wanted} as compiled in {archive}")
    print(f"{library} contains libvpx, by its two limit messages, and "
          + ", ".join(f"{wanted} of {unix}" for unix, _, wanted in FUNCTIONS))


if __name__ == "__main__":
    main()
