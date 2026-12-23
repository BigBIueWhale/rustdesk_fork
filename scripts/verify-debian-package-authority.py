#!/usr/bin/env python3
"""Check a finished package for Debian before anybody installs it.

Its service runs as root. A file that another account can change, a missing check of polkit or a changed script in it
would make that account root. So every file has to be on the list here, with its owner and mode, and the unit, the rule for
polkit and the scripts have to be those of the tree. scripts/build calls this for each package."""

import argparse
import hashlib
import io
import json
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import xml.etree.ElementTree as ET
from email.parser import BytesParser
from pathlib import Path


POLKIT_ACTION_IDS = {
    "com.carriez.RustDesk.set-unattended-password",
    "com.carriez.RustDesk.set-incoming-recording",
    "com.carriez.RustDesk.set-public-port",
}
POLKIT_POLICY_SOURCE = Path("res/com.carriez.RustDesk.policy")
POLKIT_POLICY_MEMBER = "./usr/share/polkit-1/actions/com.carriez.RustDesk.policy"
POLKIT_POLICY_DEFAULTS = {
    "allow_any": "auth_admin",
    "allow_inactive": "auth_admin",
    "allow_active": "auth_admin",
}
MAINTAINER_SCRIPTS = ("config", "templates", "preinst", "postinst", "prerm", "postrm")
CONFFILE_PATHS = (
    "./etc/init.d/rustdesk",
)
DATA_EXECUTABLES = {
    "./etc/init.d/rustdesk",
    "./usr/lib/rustdesk-fork/way-back",
    "./usr/share/rustdesk/files/manual/rustdesk-service",
    "./usr/share/rustdesk/files/openrc/rustdesk",
    "./usr/share/rustdesk/files/runit/run",
    "./usr/share/rustdesk/rustdesk",
    "./usr/share/rustdesk/rustdesk-screen",
}
FLUTTER_LIBRARIES = {
    "./usr/share/rustdesk/lib/libapp.so",
    "./usr/share/rustdesk/lib/libdesktop_drop_plugin.so",
    "./usr/share/rustdesk/lib/libdesktop_multi_window_plugin.so",
    "./usr/share/rustdesk/lib/libfile_selector_linux_plugin.so",
    "./usr/share/rustdesk/lib/libflutter_custom_cursor_plugin.so",
    "./usr/share/rustdesk/lib/libflutter_linux_gtk.so",
    "./usr/share/rustdesk/lib/librustdesk.so",
    "./usr/share/rustdesk/lib/libscreen_retriever_plugin.so",
    "./usr/share/rustdesk/lib/libtexture_rgba_renderer_plugin.so",
    "./usr/share/rustdesk/lib/liburl_launcher_linux_plugin.so",
    "./usr/share/rustdesk/lib/libwindow_manager_plugin.so",
    "./usr/share/rustdesk/lib/libwindow_size_plugin.so",
}
DATA_REQUIRED_DIRECTORIES = {
    ".",
    "./etc",
    "./etc/init.d",
    "./usr",
    "./usr/bin",
    "./usr/lib",
    "./usr/lib/rustdesk-fork",
    "./usr/lib/firmware",
    "./usr/lib/firmware/edid",
    "./usr/lib/systemd",
    "./usr/lib/systemd/system",
    "./usr/lib/udev",
    "./usr/lib/udev/rules.d",
    "./usr/share",
    "./usr/share/applications",
    "./usr/share/icons",
    "./usr/share/icons/hicolor",
    "./usr/share/icons/hicolor/256x256",
    "./usr/share/icons/hicolor/256x256/apps",
    "./usr/share/icons/hicolor/scalable",
    "./usr/share/icons/hicolor/scalable/apps",
    "./usr/share/polkit-1",
    "./usr/share/polkit-1/actions",
    "./usr/share/rustdesk",
    "./usr/share/rustdesk/data",
    "./usr/share/rustdesk/data/flutter_assets",
    "./usr/share/rustdesk/files",
    "./usr/share/rustdesk/files/manual",
    "./usr/share/rustdesk/files/openrc",
    "./usr/share/rustdesk/files/runit",
    "./usr/share/rustdesk/lib",
}
DATA_REQUIRED_FILES = {
    "./etc/init.d/rustdesk",
    "./usr/lib/firmware/edid/rustdesk-monitor.bin",
    "./usr/lib/systemd/system/rustdesk.service",
    "./usr/lib/udev/rules.d/60-rustdesk.rules",
    "./usr/lib/rustdesk-fork/libxdo.so.3",
    "./usr/lib/rustdesk-fork/way-back",
    "./usr/share/applications/rustdesk-link.desktop",
    "./usr/share/applications/rustdesk.desktop",
    "./usr/share/icons/hicolor/256x256/apps/rustdesk.png",
    "./usr/share/icons/hicolor/scalable/apps/rustdesk.svg",
    POLKIT_POLICY_MEMBER,
    "./usr/share/rustdesk/data/flutter_assets/AssetManifest.bin",
    "./usr/share/rustdesk/data/flutter_assets/FontManifest.json",
    "./usr/share/rustdesk/data/flutter_assets/NOTICES.Z",
    "./usr/share/rustdesk/data/icudtl.dat",
    "./usr/share/rustdesk/files/manual/rustdesk-service",
    "./usr/share/rustdesk/files/openrc/rustdesk",
    "./usr/share/rustdesk/files/runit/run",
    "./usr/share/rustdesk/files/native-xdo-COPYRIGHT",
    "./usr/share/rustdesk/files/native-xdo-SOURCE.txt",
    "./usr/share/rustdesk/rustdesk",
    "./usr/share/rustdesk/rustdesk-screen",
}
DATA_REQUIRED_FILES.update(FLUTTER_LIBRARIES)
DATA_REQUIRED_SYMLINKS = {
    "./usr/bin/rustdesk": "../share/rustdesk/rustdesk",
}
DATA_VARIABLE_ROOT = "./usr/share/rustdesk/data/flutter_assets"
PRIMARY_BINARY = "./usr/share/rustdesk/rustdesk"
RUNNER_BINARIES = {PRIMARY_BINARY}
# These are started by themselves. All other files with machine code are libraries.
PROGRAMS = {*RUNNER_BINARIES, "./usr/share/rustdesk/rustdesk-screen"}
NATIVE_XDO_LIBRARY = "./usr/lib/rustdesk-fork/libxdo.so.3"
MANDATORY_ELVES = RUNNER_BINARIES | FLUTTER_LIBRARIES | {NATIVE_XDO_LIBRARY}
DATA_REQUIRED = {
    name: ("dir", 0o755) for name in DATA_REQUIRED_DIRECTORIES
}
DATA_REQUIRED.update({
    name: (
        "file",
        0o755
        if name in DATA_EXECUTABLES
        else 0o644,
    )
    for name in DATA_REQUIRED_FILES
})
CONTROL_REQUIRED = {
    "./control": ("file", 0o644),
    "./conffiles": ("file", 0o644),
    "./md5sums": ("file", 0o644),
    "./config": ("file", 0o755),
    "./templates": ("file", 0o644),
    "./preinst": ("file", 0o755),
    "./postinst": ("file", 0o755),
    "./prerm": ("file", 0o755),
    "./postrm": ("file", 0o755),
}
DYNAMIC_STRING_TAGS = {
    1: "NEEDED",
    14: "SONAME",
    15: "RPATH",
    29: "RUNPATH",
    0x6FFFFEFA: "CONFIG",
    0x6FFFFEFB: "DEPAUDIT",
    0x6FFFFEFC: "AUDIT",
    0x7FFFFFFD: "AUXILIARY",
    0x7FFFFFFF: "FILTER",
}
FORBIDDEN_DYNAMIC_LOADER_TAGS = {
    0x6FFFFEFA,
    0x6FFFFEFB,
    0x6FFFFEFC,
    0x7FFFFFFD,
    0x7FFFFFFF,
}
SAFE_NEEDED_NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._+@-]*\Z")
EXPECTED_PROGRAM_INTERPRETER = b"/lib64/ld-linux-x86-64.so.2\0"


class ValidationError(Exception):
    pass


def fail(message):
    print(f"FAIL Debian package authority: {message}", file=sys.stderr)
    sys.exit(1)


def xml_tag_name(tag):
    return tag.rsplit("}", 1)[-1]


def validate_polkit_policy(contents, label):
    try:
        root = ET.fromstring(contents)
    except ET.ParseError as err:
        raise ValidationError(f"{label}: XML parse failed: {err}") from err
    if xml_tag_name(root.tag) != "policyconfig":
        raise ValidationError(f"{label}: root element is not policyconfig")

    actions = [child for child in root if xml_tag_name(child.tag) == "action"]
    if (len(actions) != len(POLKIT_ACTION_IDS)
            or {action.get("id") for action in actions} != POLKIT_ACTION_IDS):
        raise ValidationError(f"{label}: unexpected action inventory")
    for action in actions:
        defaults = [child for child in action if xml_tag_name(child.tag) == "defaults"]
        if len(defaults) != 1:
            raise ValidationError(
                f"{label}: expected exactly one defaults block, found {len(defaults)}"
            )
        entries = [
            (xml_tag_name(child.tag), (child.text or "").strip())
            for child in defaults[0]
        ]
        values = dict(entries)
        if len(entries) != len(POLKIT_POLICY_DEFAULTS) or values != POLKIT_POLICY_DEFAULTS:
            raise ValidationError(
                f"{label}: defaults are {entries!r}, expected {POLKIT_POLICY_DEFAULTS!r}"
            )


def load_polkit_policy(repo):
    path = repo / POLKIT_POLICY_SOURCE
    try:
        contents = path.read_bytes()
    except OSError as err:
        raise ValidationError(f"cannot read {POLKIT_POLICY_SOURCE}: {err}") from err
    validate_polkit_policy(contents, str(POLKIT_POLICY_SOURCE))
    return contents


def load_maintainer_scripts(repo):
    scripts = {}
    for name in MAINTAINER_SCRIPTS:
        source = Path("res/DEBIAN") / name
        try:
            scripts[name] = (repo / source).read_bytes()
        except OSError as err:
            raise ValidationError(f"cannot read {source}: {err}") from err
    return scripts


def is_under(name, prefix):
    return name == prefix or name.startswith(f"{prefix}/")


def canonical_tar_text_field(field, label):
    nul = field.find(b"\0")
    if nul < 0:
        return field
    if any(field[nul + 1:]):
        raise ValidationError(f"{label}: tar text field has nonzero bytes after NUL")
    return field[:nul]


def raw_tar_member_name(archive, member, label):
    if member.pax_headers:
        raise ValidationError(f"{label}: extended tar path metadata is forbidden")
    archive.fileobj.seek(member.offset)
    header = archive.fileobj.read(512)
    if len(header) != 512:
        raise ValidationError(f"{label}: archive member header is truncated")
    type_flag = header[156:157]
    if member.isdir():
        expected_type = tarfile.DIRTYPE
    elif member.isfile():
        expected_type = tarfile.REGTYPE
    else:
        expected_type = member.type
    if type_flag != expected_type:
        raise ValidationError(f"{label}: extended or mismatched tar member header is forbidden")

    name_bytes = canonical_tar_text_field(header[:100], f"{label}:name")
    link_bytes = canonical_tar_text_field(header[157:257], f"{label}:linkname")
    user_bytes = canonical_tar_text_field(header[265:297], f"{label}:uname")
    group_bytes = canonical_tar_text_field(header[297:329], f"{label}:gname")
    prefix_bytes = canonical_tar_text_field(header[345:500], f"{label}:prefix")
    if (member.isfile() or member.isdir()) and link_bytes:
        raise ValidationError(f"{label}: regular file or directory has a nonempty tar link name")
    if member.issym():
        try:
            decoded_link = link_bytes.decode("utf-8")
        except UnicodeDecodeError as err:
            raise ValidationError(f"{label}: symbolic-link target is not UTF-8") from err
        if member.linkname != decoded_link:
            raise ValidationError(f"{label}: tar parser normalized the symbolic-link target")
    if user_bytes != b"root" or group_bytes != b"root":
        raise ValidationError(f"{label}: tar owner names are not canonical root/root")
    if prefix_bytes:
        name_bytes = prefix_bytes + b"/" + name_bytes
    try:
        return name_bytes.decode("utf-8")
    except UnicodeDecodeError as err:
        raise ValidationError(f"{label}: archive member name is not UTF-8") from err


def tar_members_from_stream(data, label):
    try:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:*") as archive:
            members = {}
            for member in archive.getmembers():
                stored_name = raw_tar_member_name(archive, member, label)
                if stored_name.startswith("/"):
                    raise ValidationError(f"{label}: archive member has an absolute name: {stored_name!r}")
                if stored_name == "./":
                    if not member.isdir():
                        raise ValidationError(f"{label}: archive root is not a directory")
                    name = "."
                else:
                    if not stored_name.startswith("./"):
                        raise ValidationError(
                            f"{label}: archive member lacks the canonical ./ prefix: {stored_name!r}"
                        )
                    if stored_name.endswith("/"):
                        if not member.isdir():
                            raise ValidationError(
                                f"{label}: non-directory archive member has a trailing slash: {stored_name!r}"
                            )
                        if stored_name.endswith("//"):
                            raise ValidationError(
                                f"{label}: directory archive member has redundant trailing slashes: {stored_name!r}"
                            )
                        raw_name = stored_name[:-1]
                    elif member.isdir():
                        raise ValidationError(
                            f"{label}: directory archive member lacks its canonical trailing slash: {stored_name!r}"
                        )
                    else:
                        raw_name = stored_name
                    if any(character in raw_name for character in ("\n", "\r", "\0")):
                        raise ValidationError(f"{label}: archive member has an unsupported name")
                    relative = raw_name[2:]
                    if not relative or any(part in ("", ".", "..") for part in relative.split("/")):
                        raise ValidationError(f"{label}: archive member has a non-canonical name: {stored_name!r}")
                    name = raw_name
                if member.name != name:
                    raise ValidationError(
                        f"{label}: tar parser normalized {stored_name!r} to unexpected {member.name!r}"
                    )
                if name in members:
                    raise ValidationError(f"{label}: duplicate archive member: {name}")
                members[name] = member
            return members
    except tarfile.TarError as err:
        raise ValidationError(f"{label}: failed to read tar stream: {err}") from err


def tar_stream_from_deb(deb, option):
    if shutil.which("dpkg-deb") is None:
        raise ValidationError("dpkg-deb is required")
    try:
        return subprocess.check_output(["dpkg-deb", option, str(deb)])
    except subprocess.CalledProcessError as err:
        raise ValidationError(f"{deb}: dpkg-deb {option} failed with status {err.returncode}") from err


def require_root_owned(member, label):
    if member.uid != 0 or member.gid != 0:
        raise ValidationError(f"{label}: owner is {member.uid}/{member.gid}, expected 0/0")


def require_member(members, path, expected_kind, expected_mode, label):
    member = members.get(path)
    if member is None:
        raise ValidationError(f"{label}: missing required archive member {path}")
    require_root_owned(member, f"{label}:{path}")
    if expected_kind == "dir" and not member.isdir():
        raise ValidationError(f"{label}:{path}: expected directory")
    if expected_kind == "file" and not member.isfile():
        raise ValidationError(f"{label}:{path}: expected regular file")
    if member.mode != expected_mode:
        raise ValidationError(f"{label}:{path}: mode {member.mode:o}, expected {expected_mode:o}")


def require_symlink(members, path, expected_target, label):
    member = members.get(path)
    if member is None:
        raise ValidationError(f"{label}: missing required archive member {path}")
    require_root_owned(member, f"{label}:{path}")
    if not member.issym():
        raise ValidationError(f"{label}:{path}: expected symbolic link")
    if member.mode != 0o777:
        raise ValidationError(f"{label}:{path}: mode {member.mode:o}, expected 777")
    if member.linkname != expected_target:
        raise ValidationError(
            f"{label}:{path}: target {member.linkname!r}, expected {expected_target!r}"
        )


def validate_data_members(members, label):
    for name, member in members.items():
        require_root_owned(member, f"{label}:{name}")
        expected = (
            0o777
            if member.issym()
            else 0o755
            if member.isdir()
            else 0o755
            if name in DATA_EXECUTABLES
            else 0o644
        )
        if not member.isfile() and not member.isdir() and not member.issym():
            raise ValidationError(
                f"{label}:{name}: package tree must contain only regular files, directories, and the exact command symlink"
            )
        if member.mode != expected:
            raise ValidationError(f"{label}:{name}: mode {member.mode:o}, expected {expected:o}")

    directories = {name for name, member in members.items() if member.isdir()}
    files = {name for name, member in members.items() if member.isfile()}
    symlinks = {
        name: member.linkname for name, member in members.items() if member.issym()
    }
    missing_directories = DATA_REQUIRED_DIRECTORIES - directories
    missing_files = DATA_REQUIRED_FILES - files
    missing_symlinks = set(DATA_REQUIRED_SYMLINKS) - set(symlinks)
    unexpected_directories = {
        name for name in directories
        if name not in DATA_REQUIRED_DIRECTORIES
        and not is_under(name, DATA_VARIABLE_ROOT)
    }
    unexpected_files = {
        name for name in files
        if name not in DATA_REQUIRED_FILES
        and not is_under(name, DATA_VARIABLE_ROOT)
    }
    unexpected_symlinks = set(symlinks) - set(DATA_REQUIRED_SYMLINKS)
    wrong_symlinks = {
        name: target
        for name, target in symlinks.items()
        if DATA_REQUIRED_SYMLINKS.get(name) != target
    }
    if (missing_directories or missing_files or missing_symlinks
            or unexpected_directories or unexpected_files or unexpected_symlinks
            or wrong_symlinks):
        raise ValidationError(
            f"{label}: data inventory differs: "
            f"missing directories {sorted(missing_directories)}, "
            f"missing files {sorted(missing_files)}, "
            f"missing symlinks {sorted(missing_symlinks)}, "
            f"unexpected directories {sorted(unexpected_directories)}, "
            f"unexpected files {sorted(unexpected_files)}, "
            f"unexpected symlinks {sorted(unexpected_symlinks)}, "
            f"wrong symlinks {sorted(wrong_symlinks.items())}"
        )


def validate_control_members(members, label):
    expected_names = {".", *CONTROL_REQUIRED}
    if set(members) != expected_names:
        raise ValidationError(
            f"{label}: control inventory differs: {sorted(set(members) - expected_names)} extra, "
            f"{sorted(expected_names - set(members))} missing"
        )
    root = members["."]
    require_root_owned(root, f"{label}:.")
    if not root.isdir() or root.mode != 0o755:
        raise ValidationError(f"{label}:.: expected mode-755 directory")


def expected_elf_runpath(name):
    basename = Path(name).name
    if name in RUNNER_BINARIES:
        return ("$ORIGIN/lib",)
    if is_under(name, "./usr/share/rustdesk/lib") and (
        basename == "libflutter_linux_gtk.so" or basename.endswith("_plugin.so")
    ):
        return ("$ORIGIN",)
    return ()


def dynamic_string_values(dynamic_entries, string_table, label):
    if not string_table or string_table[0] != 0 or string_table[-1] != 0:
        raise ValidationError(f"{label}: ELF dynamic string table must begin and end with NUL")
    values = {}
    for tag, offset in dynamic_entries:
        name = DYNAMIC_STRING_TAGS.get(tag)
        if name is None:
            continue
        if offset >= len(string_table):
            raise ValidationError(f"{label}: {name} string offset is out of bounds")
        end = string_table.find(b"\0", offset)
        if end < 0:
            raise ValidationError(f"{label}: {name} string is not NUL-terminated")
        try:
            value = string_table[offset:end].decode("ascii")
        except UnicodeDecodeError as err:
            raise ValidationError(f"{label}: {name} string is not ASCII") from err
        values.setdefault(tag, []).append(value)
    return values


def dynamic_runpath(dynamic_entries, string_table, name, label):
    values = dynamic_string_values(dynamic_entries, string_table, label)
    forbidden = sorted(
        DYNAMIC_STRING_TAGS[tag]
        for tag in FORBIDDEN_DYNAMIC_LOADER_TAGS
        if tag in values
    )
    if forbidden:
        raise ValidationError(f"{label}: forbidden dynamic loader tags are present: {forbidden}")

    for needed in values.get(1, []):
        if SAFE_NEEDED_NAME.fullmatch(needed) is None:
            raise ValidationError(f"{label}: NEEDED is not a safe dependency basename: {needed!r}")
    sonames = values.get(14, [])
    if len(sonames) > 1:
        raise ValidationError(f"{label}: multiple SONAME entries are forbidden")
    if sonames and sonames[0] != Path(name).name:
        raise ValidationError(
            f"{label}: SONAME {sonames[0]!r} does not match the installed basename {Path(name).name!r}"
        )

    rpaths = values.get(15, [])
    runpaths = values.get(29, [])
    if rpaths:
        raise ValidationError(f"{label}: legacy RPATH is forbidden")
    if len(runpaths) > 1:
        raise ValidationError(f"{label}: multiple RUNPATH entries are forbidden")
    if not runpaths:
        return (), False
    value = runpaths[0]
    return tuple(value.split(":")) if value else (), True


def validate_runpath_policy(actual, present, name, label):
    expected = expected_elf_runpath(name)
    if actual != expected or present != bool(expected):
        raise ValidationError(
            f"{label}: unexpected RUNPATH {actual!r} "
            f"(present={present}), expected {expected!r}"
        )


def validate_elf_identity(contents, name, label):
    if len(contents) < 64:
        raise ValidationError(f"{label}: ELF header is truncated")
    if contents[4] != 2:
        raise ValidationError(f"{label}: ELF class is not 64-bit")
    if contents[5] != 1:
        raise ValidationError(f"{label}: ELF byte order is not little-endian")
    if contents[6] != 1:
        raise ValidationError(f"{label}: ELF identification version is not current")
    try:
        (
            elf_type,
            machine,
            version,
            entry,
            program_offset,
            _section_offset,
            _flags,
            header_size,
            program_entry_size,
            program_count,
            _section_entry_size,
            _section_count,
            _section_name_index,
        ) = struct.unpack_from("<HHIQQQIHHHHHH", contents, 16)
    except struct.error as err:
        raise ValidationError(f"{label}: ELF header cannot be decoded") from err
    if version != 1 or header_size != 64:
        raise ValidationError(f"{label}: ELF header version or size is invalid")
    if machine != 62:
        raise ValidationError(f"{label}: ELF machine is not x86-64")
    expected_types = (2, 3) if name in PROGRAMS else (3,)
    if elf_type not in expected_types:
        expected_text = "ET_EXEC or ET_DYN" if len(expected_types) == 2 else "ET_DYN"
        raise ValidationError(f"{label}: ELF type is {elf_type}, expected {expected_text}")
    if program_count == 0 or program_count == 0xffff or program_entry_size != 56:
        raise ValidationError(f"{label}: ELF program-header table is absent or unsupported")
    program_table_end = program_offset + program_entry_size * program_count
    if program_offset < header_size or program_table_end > len(contents):
        raise ValidationError(f"{label}: ELF program-header table is out of bounds")
    load_segments = []
    dynamic_segments = []
    interpreter_segments = []
    stack_segments = []
    for index in range(program_count):
        offset = program_offset + index * program_entry_size
        try:
            (
                segment_type,
                segment_flags,
                file_offset,
                virtual_address,
                physical_address,
                file_size,
                memory_size,
                align,
            ) = struct.unpack_from("<IIQQQQQQ", contents, offset)
        except struct.error as err:
            raise ValidationError(f"{label}: ELF program header cannot be decoded") from err
        if segment_type == 1:
            if file_size > memory_size or file_offset + file_size > len(contents):
                raise ValidationError(f"{label}: ELF load segment is out of bounds")
            if virtual_address + memory_size >= (1 << 64):
                raise ValidationError(f"{label}: ELF load segment virtual range overflows")
            if segment_flags & 1 and segment_flags & 2:
                raise ValidationError(f"{label}: ELF load segment is writable and executable")
            if (align not in (0, 1)
                    and (align & (align - 1) != 0 or file_offset % align != virtual_address % align)):
                raise ValidationError(f"{label}: ELF load segment alignment is invalid")
            load_segments.append((file_offset, virtual_address, file_size, segment_flags))
        elif segment_type == 2:
            dynamic_segments.append((file_offset, virtual_address, file_size, memory_size, align))
        elif segment_type == 3:
            interpreter_segments.append(
                (file_offset, virtual_address, file_size, memory_size, segment_flags, align)
            )
        elif segment_type == 0x6474E551:
            stack_segments.append((
                file_offset,
                virtual_address,
                physical_address,
                file_size,
                memory_size,
                segment_flags,
                align,
            ))

    if name in PROGRAMS:
        entry_loads = [
            segment for segment in load_segments
            if segment[1] <= entry < segment[1] + segment[2]
        ]
        if entry == 0 or len(entry_loads) != 1 or not entry_loads[0][3] & 1:
            raise ValidationError(f"{label}: ELF runner entry is not in one file-backed executable load segment")
        if len(interpreter_segments) != 1:
            raise ValidationError(f"{label}: ELF runner must contain exactly one program interpreter")
        (
            interpreter_offset,
            interpreter_address,
            interpreter_size,
            interpreter_memory_size,
            interpreter_flags,
            interpreter_align,
        ) = interpreter_segments[0]
        if (interpreter_size != len(EXPECTED_PROGRAM_INTERPRETER)
                or interpreter_memory_size != interpreter_size
                or interpreter_flags != 4
                or interpreter_align != 1
                or interpreter_offset + interpreter_size > len(contents)
                or contents[interpreter_offset:interpreter_offset + interpreter_size] != EXPECTED_PROGRAM_INTERPRETER):
            raise ValidationError(f"{label}: ELF runner program interpreter is not exact")
        interpreter_loads = [
            segment for segment in load_segments
            if interpreter_offset >= segment[0]
            and interpreter_offset + interpreter_size <= segment[0] + segment[2]
            and interpreter_address >= segment[1]
            and interpreter_address + interpreter_size <= segment[1] + segment[2]
            and interpreter_offset - segment[0] == interpreter_address - segment[1]
        ]
        if len(interpreter_loads) != 1:
            raise ValidationError(f"{label}: ELF runner program interpreter is not consistently mapped")
    elif interpreter_segments:
        raise ValidationError(f"{label}: ELF shared object contains a program interpreter")

    if len(stack_segments) != 1:
        raise ValidationError(f"{label}: ELF must contain exactly one GNU stack header")
    (
        stack_offset,
        stack_address,
        stack_physical_address,
        stack_file_size,
        stack_memory_size,
        stack_flags,
        stack_align,
    ) = stack_segments[0]
    if (stack_offset != 0
            or stack_address != 0
            or stack_physical_address != 0
            or stack_file_size != 0
            or stack_memory_size != 0):
        raise ValidationError(f"{label}: ELF GNU stack header must not describe file or memory contents")
    if stack_flags != 6:
        raise ValidationError(f"{label}: ELF GNU stack permissions are not exact non-executable RW")
    if stack_align not in (0, 1) and stack_align & (stack_align - 1) != 0:
        raise ValidationError(f"{label}: ELF GNU stack alignment is not ABI-valid")
    if len(dynamic_segments) != 1:
        raise ValidationError(f"{label}: ELF must contain exactly one dynamic segment")
    dynamic_offset, dynamic_address, dynamic_size, dynamic_memory_size, dynamic_align = dynamic_segments[0]
    if (dynamic_size < 16
            or dynamic_size % 16 != 0
            or dynamic_size > dynamic_memory_size
            or dynamic_offset + dynamic_size > len(contents)):
        raise ValidationError(f"{label}: ELF dynamic segment is out of bounds")
    if (dynamic_align != 8
            or dynamic_offset % dynamic_align != dynamic_address % dynamic_align):
        raise ValidationError(f"{label}: ELF dynamic segment does not have canonical 8-byte alignment")
    dynamic_loads = [
        segment for segment in load_segments
        if dynamic_offset >= segment[0]
        and dynamic_offset + dynamic_size <= segment[0] + segment[2]
        and dynamic_address >= segment[1]
        and dynamic_address + dynamic_size <= segment[1] + segment[2]
        and dynamic_offset - segment[0] == dynamic_address - segment[1]
    ]
    if len(dynamic_loads) != 1:
        raise ValidationError(f"{label}: ELF dynamic segment is not consistently mapped by one load segment")

    dynamic_entries = []
    terminated = False
    for offset in range(dynamic_offset, dynamic_offset + dynamic_size, 16):
        try:
            tag, value = struct.unpack_from("<QQ", contents, offset)
        except struct.error as err:
            raise ValidationError(f"{label}: ELF dynamic entry cannot be decoded") from err
        if terminated:
            if tag != 0 or value != 0:
                raise ValidationError(f"{label}: ELF dynamic segment has data after DT_NULL")
            continue
        if tag == 0:
            if value != 0:
                raise ValidationError(f"{label}: ELF DT_NULL entry has a nonzero value")
            terminated = True
        else:
            dynamic_entries.append((tag, value))
    if not terminated:
        raise ValidationError(f"{label}: ELF dynamic segment is not DT_NULL-terminated")

    if name not in PROGRAMS and any(
        tag == 0x6FFFFFFB and value & 0x08000000 for tag, value in dynamic_entries
    ):
        raise ValidationError(f"{label}: ELF shared object is marked DF_1_PIE")

    string_addresses = [value for tag, value in dynamic_entries if tag == 5]
    string_sizes = [value for tag, value in dynamic_entries if tag == 10]
    if len(string_addresses) != 1 or len(string_sizes) != 1 or string_sizes[0] == 0:
        raise ValidationError(f"{label}: ELF must contain one bounded dynamic string table")
    string_address = string_addresses[0]
    string_size = string_sizes[0]
    string_loads = [
        segment for segment in load_segments
        if string_address >= segment[1]
        and string_address + string_size <= segment[1] + segment[2]
    ]
    if len(string_loads) != 1:
        raise ValidationError(f"{label}: ELF dynamic string table is not mapped by one load segment")
    string_load = string_loads[0]
    string_offset = string_load[0] + (string_address - string_load[1])
    if string_offset + string_size > len(contents):
        raise ValidationError(f"{label}: ELF dynamic string table is out of bounds")
    string_table = contents[string_offset:string_offset + string_size]
    return dynamic_runpath(dynamic_entries, string_table, name, label)


def validate_elf_runpaths(deb, data_tar, members):
    try:
        with tarfile.open(fileobj=io.BytesIO(data_tar), mode="r:*") as archive:
            for name, member in sorted(members.items()):
                if not member.isfile():
                    continue
                extracted = archive.extractfile(member)
                if extracted is None:
                    raise ValidationError(f"{deb}:data:{name}: cannot read archive member")
                contents = extracted.read()
                is_elf = contents.startswith(b"\x7fELF")
                if name in MANDATORY_ELVES and not is_elf:
                    raise ValidationError(f"{deb}:data:{name}: required runtime object is not ELF")
                if not is_elf:
                    continue
                actual, present = validate_elf_identity(contents, name, f"{deb}:data:{name}")
                validate_runpath_policy(actual, present, name, f"{deb}:data:{name}")
    except tarfile.TarError as err:
        raise ValidationError(f"{deb}: failed to inspect data archive ELF runpaths: {err}") from err


def archive_member_bytes(archive_data, member, label):
    try:
        with tarfile.open(fileobj=io.BytesIO(archive_data), mode="r:*") as archive:
            extracted = archive.extractfile(member)
            if extracted is None:
                raise ValidationError(f"{label}: cannot read archive member")
            return extracted.read()
    except tarfile.TarError as err:
        raise ValidationError(f"{label}: failed to read archive member: {err}") from err


def validate_conffiles(control_tar, control_members, label):
    contents = archive_member_bytes(
        control_tar,
        control_members["./conffiles"],
        f"{label}:./conffiles",
    )
    expected = "".join(f"{name[1:]}\n" for name in CONFFILE_PATHS).encode("ascii")
    if contents != expected:
        raise ValidationError(f"{label}:./conffiles: content differs from the exact configuration inventory")


def validate_md5sums(data_tar, data_members, control_tar, control_members, label):
    contents = archive_member_bytes(
        control_tar,
        control_members["./md5sums"],
        f"{label}:control:./md5sums",
    )
    try:
        text = contents.decode("ascii")
    except UnicodeDecodeError as err:
        raise ValidationError(f"{label}:control:./md5sums: content is not ASCII") from err
    if not text.endswith("\n"):
        raise ValidationError(f"{label}:control:./md5sums: missing final newline")

    recorded = {}
    for line in text.splitlines():
        match = re.fullmatch(r"([0-9a-f]{32})  (/[^\r\n]+)", line)
        if match is None:
            raise ValidationError(f"{label}:control:./md5sums: malformed line")
        name = f".{match.group(2)}"
        if name in recorded:
            raise ValidationError(f"{label}:control:./md5sums: duplicate path {name}")
        recorded[name] = match.group(1)

    expected_names = {
        name for name, member in data_members.items()
        if member.isfile() and name not in CONFFILE_PATHS
    }
    if set(recorded) != expected_names:
        raise ValidationError(
            f"{label}:control:./md5sums: inventory differs: "
            f"{sorted(set(recorded) - expected_names)} extra, "
            f"{sorted(expected_names - set(recorded))} missing"
        )

    try:
        with tarfile.open(fileobj=io.BytesIO(data_tar), mode="r:*") as archive:
            for name in sorted(expected_names):
                extracted = archive.extractfile(data_members[name])
                if extracted is None:
                    raise ValidationError(f"{label}:data:{name}: cannot read for md5sums verification")
                digest = hashlib.md5()
                for chunk in iter(lambda: extracted.read(1024 * 1024), b""):
                    digest.update(chunk)
                if digest.hexdigest() != recorded[name]:
                    raise ValidationError(f"{label}:control:./md5sums: digest differs for {name}")
    except tarfile.TarError as err:
        raise ValidationError(f"{label}: failed to verify md5sums: {err}") from err


def validate_polkit_dependency(contents, label):
    control = BytesParser().parsebytes(contents, headersonly=True)
    dependencies = control.get_all("Depends", [])
    if (len(dependencies) != 1
            or "polkitd" not in {group.strip() for group in dependencies[0].split(",")}):
        raise ValidationError(f"{label}: required standalone polkitd dependency is absent")


def validate_deb(deb, expected_systemd_unit=None, expected_polkit_policy=None,
                 *, expected_maintainer_scripts):
    if set(expected_maintainer_scripts) != set(MAINTAINER_SCRIPTS):
        raise ValidationError("expected maintainer-script inventory differs")
    data_tar = tar_stream_from_deb(deb, "--fsys-tarfile")
    data_members = tar_members_from_stream(data_tar, f"{deb}:--fsys-tarfile")
    control_tar = tar_stream_from_deb(deb, "--ctrl-tarfile")
    control_members = tar_members_from_stream(control_tar, f"{deb}:--ctrl-tarfile")
    validate_data_members(data_members, f"{deb}:data")
    validate_control_members(control_members, f"{deb}:control")
    validate_polkit_dependency(
        archive_member_bytes(control_tar, control_members["./control"], f"{deb}:control:./control"),
        f"{deb}:control:./control",
    )
    for path, (kind, mode) in DATA_REQUIRED.items():
        require_member(data_members, path, kind, mode, f"{deb}:data")
    for path, target in DATA_REQUIRED_SYMLINKS.items():
        require_symlink(data_members, path, target, f"{deb}:data")
    for path, (kind, mode) in CONTROL_REQUIRED.items():
        require_member(control_members, path, kind, mode, f"{deb}:control")
    for name in MAINTAINER_SCRIPTS:
        path = "./" + name
        actual = archive_member_bytes(control_tar, control_members[path], f"{deb}:control:{path}")
        if actual != expected_maintainer_scripts[name]:
            raise ValidationError(f"{deb}:control:{path}: bytes differ from res/DEBIAN/{name}")
    validate_conffiles(control_tar, control_members, f"{deb}:control")
    if expected_systemd_unit is not None:
        actual_systemd_unit = archive_member_bytes(
            data_tar,
            data_members["./usr/lib/systemd/system/rustdesk.service"],
            f"{deb}:data:./usr/lib/systemd/system/rustdesk.service",
        )
        if actual_systemd_unit != expected_systemd_unit:
            raise ValidationError(
                f"{deb}:data:./usr/lib/systemd/system/rustdesk.service: bytes differ from res/rustdesk.service"
            )
    actual_polkit_policy = archive_member_bytes(
        data_tar,
        data_members[POLKIT_POLICY_MEMBER],
        f"{deb}:data:{POLKIT_POLICY_MEMBER}",
    )
    validate_polkit_policy(
        actual_polkit_policy,
        f"{deb}:data:{POLKIT_POLICY_MEMBER}",
    )
    if (expected_polkit_policy is not None
            and actual_polkit_policy != expected_polkit_policy):
        raise ValidationError(
            f"{deb}:data:{POLKIT_POLICY_MEMBER}: bytes differ from {POLKIT_POLICY_SOURCE}"
        )
    validate_elf_runpaths(deb, data_tar, data_members)
    validate_md5sums(data_tar, data_members, control_tar, control_members, str(deb))


def check(deb, repo):
    """Compare the package with the tree that it was built from. Raise ValidationError."""
    repo = Path(repo).resolve()
    validate_deb(Path(deb).resolve(), (repo / "res/rustdesk.service").read_bytes(), load_polkit_policy(repo),
                 expected_maintainer_scripts=load_maintainer_scripts(repo))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", default=".", help="the tree that the package was built from")
    parser.add_argument("--deb", action="append", required=True)
    args = parser.parse_args()
    for deb in args.deb:
        try:
            check(deb, args.repo)
        except ValidationError as err:
            fail(str(err))
        print(f"ok  Debian package archive verified: {deb}")


if __name__ == "__main__":
    main()
