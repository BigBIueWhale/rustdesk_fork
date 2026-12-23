#!/usr/bin/env python3
# -*- coding: utf-8 -*-

import hashlib
import json
import os
import sys
import uuid
import argparse
import datetime
import subprocess
import re
import runpy
import platform
from pathlib import Path
import shutil

REPO_ROOT = Path(__file__).resolve().parents[2]

g_indent_unit = "\t"
# Both come from FORK_VERSION (docs/VERSIONING.md) through init_global_vars().
g_version = ""
g_fork_version = ""
APP_NAME_IDENTIFIER_RE = re.compile(r"^[A-Za-z](?:[A-Za-z0-9-]{0,62}[A-Za-z0-9])?$")
# Placeholder only: init_global_vars() overwrites this with the built exe's deterministic --build-date
# (SOURCE_DATE_EPOCH-derived) before any consumer reads it. Kept wall-clock-free so no build-day value
# can ever reach the .msi bytes even on an unexpected code path (R-B2).
g_build_date = ""

MAKER = "RustDesk Hardened Fork"
SOURCE_URL = "https://github.com/BigBIueWhale/rustdesk_fork"
ORIGINAL_URL = "https://github.com/rustdesk/rustdesk"

# What Windows shows about an installed program. The original project does not help with this one.
# https://learn.microsoft.com/en-us/windows/win32/msi/property-reference
g_arpsystemcomponent = {
    "Comments": {
        "msi": "ARPCOMMENTS",
        "t": "string",
        "v": "!(loc.AR_Comment)",
    },
    "Contact": {
        "msi": "ARPCONTACT",
        "v": SOURCE_URL,
    },
    "HelpLink": {
        "msi": "ARPHELPLINK",
        "v": SOURCE_URL,
    },
    "ReadMe": {
        "msi": "ARPREADME",
        "v": SOURCE_URL,
    },
}

def _reproducible_epoch():
    # R-B2: wall-clock time must NEVER enter the .msi bytes. Honor SOURCE_DATE_EPOCH (the same epoch the
    # Debian + Android builds pin, exported by build-windows.ps1); fall back to now() only for a
    # non-reproducible dev build. Single source of truth for
    # every date the .msi embeds, so no ad-hoc datetime.now() can re-introduce a build-day leak.
    sde = os.environ.get("SOURCE_DATE_EPOCH")
    return int(sde) if sde else int(datetime.datetime.now().timestamp())


def _reproducible_utc_date(fmt="%Y%m%d"):
    # A calendar date derived from SOURCE_DATE_EPOCH in UTC -- timezone-INDEPENDENT, so two builders in
    # different time zones produce the same .msi bytes. Used for MSI date fields that must be byte-stable.
    return datetime.datetime.fromtimestamp(
        _reproducible_epoch(), datetime.timezone.utc
    ).strftime(fmt)


def make_parser():
    parser = argparse.ArgumentParser(description="Msi preprocess script.")
    parser.add_argument(
        "-d",
        "--dist-dir",
        type=str,
        default="../../rustdesk",
        help="The dist directory to install.",
    )
    parser.add_argument(
        "--arp",
        action="store_true",
        help="Is ARPSYSTEMCOMPONENT",
        default=False,
    )
    parser.add_argument(
        "--custom-arp",
        type=str,
        default="{}",
        help='Custom arp properties, e.g. \'["Comments": {"msi": "ARPCOMMENTS", "v": "Remote control application."}]\'',
    )
    parser.add_argument(
        "-c", "--custom", action="store_true", help="Is custom client", default=False
    )
    parser.add_argument(
        "--app-name", type=str, default="RustDesk", help="The app name."
    )
    parser.add_argument(
        "-m",
        "--manufacturer",
        type=str,
        default=MAKER,
        help="The app manufacturer.",
    )
    return parser


def app_name_is_valid(app_name):
    return bool(APP_NAME_IDENTIFIER_RE.fullmatch(app_name))


def read_lines_and_start_index(file_path, tag_start, tag_end):
    with open(file_path, "r", encoding="utf-8") as f:
        lines = f.readlines()
    index_start = -1
    index_end = -1
    for i, line in enumerate(lines):
        if tag_start in line:
            index_start = i
        if tag_end in line:
            index_end = i

    if index_start == -1:
        print(f'Error: start tag "{tag_start}" not found')
        return None, None
    if index_end == -1:
        print(f'Error: end tag "{tag_end}" not found')
        return None, None
    return lines, index_start


def component_guid(app_name, path):
    """By this code, Windows knows the file of the version before.

    An update installs the new files first and then removes the version before. If a file has another code there,
    Windows deletes the new file with it, reports success, and the program is broken. So this formula must never
    change after hardened.7. Windows takes "A.dll" and "a.dll" for the same file, so both have the same code.
    """
    return uuid.uuid5(uuid.NAMESPACE_OID, app_name + "/" + path.lower())


def insert_components_between_tags(lines, index_start, app_name, dist_dir):
    indent = g_indent_unit * 3
    path = Path(dist_dir)
    idx = 1
    # sorted(): glob's filesystem order is not stable, so without it the component rows land in a
    # different order each build -> different .msi bytes (breaks the recorded-SHA bar, R-B2).
    for file_path in sorted(path.glob("**/*")):
        if file_path.is_file():
            if file_path.name.lower() == f"{app_name}.exe".lower():
                continue

            subdir = str(file_path.parent.relative_to(path))
            dir_attr = ""
            if subdir != ".":
                dir_attr = f'Subdirectory="{subdir}"'

            # Don't generate Component Id and File Id like 'Component_{idx}' and 'File_{idx}'
            # because it will cause error
            # "Error WIX0130	The primary key 'xxxx' is duplicated in table 'Directory'"
            comp_guid = component_guid(app_name, file_path.relative_to(path).as_posix())
            to_insert_lines = f"""
{indent}<Component Guid="{comp_guid}" {dir_attr}>
{indent}{g_indent_unit}<File Source="{file_path.as_posix()}" KeyPath="yes" Checksum="yes" />
{indent}</Component>
"""
            lines.insert(index_start + 1, to_insert_lines[1:])
            index_start += 1
            idx += 1
    return True


def gen_auto_component(app_name, dist_dir):
    return gen_content_between_tags(
        "Package/Components/RustDesk.wxs",
        "<!--$AutoComonentStart$-->",
        "<!--$AutoComponentEnd$-->",
        lambda lines, index_start: insert_components_between_tags(
            lines, index_start, app_name, dist_dir
        ),
    )


def digest_of(dist_dir):
    digest = hashlib.sha256()
    for path in sorted(Path(dist_dir).glob("**/*")):
        if path.is_file():
            content = hashlib.sha256(path.read_bytes()).hexdigest()
            digest.update(f"{path.relative_to(dist_dir).as_posix()} {content}\n".encode())
    return digest.hexdigest()


def gen_pre_vars(args, dist_dir):
    def func(lines, index_start):
        upgrade_code = uuid.uuid5(uuid.NAMESPACE_OID, app_name + ".exe")
        # A major upgrade needs a new ProductCode, or Windows Installer refuses it with error 1638.
        # WiX 4 generates a random one when <Package> omits it, which breaks reproducible builds
        # (R-B2). This one is repeated by a rebuild. A repaired program with the same version gets another one, so it
        # can replace the one before.
        product_code = uuid.uuid5(uuid.NAMESPACE_OID, f"{app_name}-{g_version}-{digest_of(dist_dir)}.msi")
        # hardened.1 to .6 all had this version, so they all have this code (see Package.wxs).
        first_releases_product_code = uuid.uuid5(
            uuid.NAMESPACE_OID, app_name + "-1.4.7.28333333.msi"
        )

        indent = g_indent_unit * 1
        to_insert_lines = [
            f'{indent}<?define Version="{g_version}" ?>\n',
            f'{indent}<?define ForkVersion="{g_fork_version}" ?>\n',
            f'{indent}<?define Manufacturer="{args.manufacturer}" ?>\n',
            f'{indent}<?define Product="{args.app_name}" ?>\n',
            f'{indent}<?define Description="{args.app_name} Installer" ?>\n',
            f'{indent}<?define ProductLower="{args.app_name.lower()}" ?>\n',
            f'{indent}<?define RegKeyRoot=".$(var.ProductLower)" ?>\n',
            f'{indent}<?define RegKeyInstall="$(var.RegKeyRoot)\\Install" ?>\n',
            f'{indent}<?define BuildDir="{dist_dir}" ?>\n',
            # build.py puts it beside the payload of setup, not into the files of the program.
            f'{indent}<?define GuardFile="{(REPO_ROOT / "target" / "rustdesk-msi-guard.exe").as_posix()}" ?>\n',
            f'{indent}<?define BuildDate="{g_build_date}" ?>\n',
            "\n",
            f"{indent}<!-- The UpgradeCode must be consistent for each product. ! -->\n"
            f'{indent}<?define UpgradeCode = "{upgrade_code}" ?>\n',
            f'{indent}<?define ProductCode = "{product_code}" ?>\n',
            f'{indent}<?define FirstReleasesProductCode = "{first_releases_product_code}" ?>\n',
        ]

        for i, line in enumerate(to_insert_lines):
            lines.insert(index_start + i + 1, line)
        return lines

    return gen_content_between_tags(
        "Package/Includes.wxi", "<!--$PreVarsStart$-->", "<!--$PreVarsEnd$-->", func
    )


def replace_app_name_in_langs(app_name):
    langs_dir = Path(sys.argv[0]).parent.joinpath("Package/Language")
    for file_path in langs_dir.glob("*.wxl"):
        with open(file_path, "r", encoding="utf-8") as f:
            lines = f.readlines()
        for i, line in enumerate(lines):
            lines[i] = line.replace("RustDesk", app_name)
        with open(file_path, "w", encoding="utf-8") as f:
            f.writelines(lines)

def gen_custom_dialog_bitmaps():
    def func(lines, index_start):
        indent = g_indent_unit * 2

        # https://wixtoolset.org/docs/tools/wixext/wixui/#customizing-a-dialog-set
        vars = [
            "WixUIBannerBmp",
            "WixUIDialogBmp",
            "WixUIExclamationIco",
            "WixUIInfoIco",
            "WixUINewIco",
            "WixUIUpIco",
        ]
        to_insert_lines = []
        for var in vars:
            if Path(f"Package/Resources/{var}.bmp").exists():
                to_insert_lines.append(
                    f'{indent}<WixVariable Id="{var}" Value="Resources\\{var}.bmp" />\n'
                )

        for i, line in enumerate(to_insert_lines):
            lines.insert(index_start + i + 1, line)
        return lines

    return gen_content_between_tags(
        "Package/Package.wxs",
        "<!--$CustomBitmapsStart$-->",
        "<!--$CustomBitmapsEnd$-->",
        func,
    )


def gen_custom_ARPSYSTEMCOMPONENT_False(args):
    def func(lines, index_start):
        indent = g_indent_unit * 2

        lines_new = []
        lines_new.append(
            f"{indent}<!--https://learn.microsoft.com/en-us/windows/win32/msi/arpsystemcomponent?redirectedfrom=MSDN-->\n"
        )
        lines_new.append(
            f'{indent}<!--<Property Id="ARPSYSTEMCOMPONENT" Value="1" />-->\n\n'
        )

        lines_new.append(
            f"{indent}<!--https://learn.microsoft.com/en-us/windows/win32/msi/property-reference-->\n"
        )
        for _, v in g_arpsystemcomponent.items():
            if "msi" in v and "v" in v:
                lines_new.append(
                    f'{indent}<Property Id="{v["msi"]}" Value="{v["v"]}" />\n'
                )

        for i, line in enumerate(lines_new):
            lines.insert(index_start + i + 1, line)
        return lines

    return gen_content_between_tags(
        "Package/Fragments/AddRemoveProperties.wxs",
        "<!--$ArpStart$-->",
        "<!--$ArpEnd$-->",
        func,
    )


def get_folder_size(folder_path):
    total_size = 0

    folder = Path(folder_path)
    for file in folder.glob("**/*"):
        if file.is_file():
            total_size += file.stat().st_size

    return total_size


def gen_custom_ARPSYSTEMCOMPONENT_True(args, dist_dir):
    def func(lines, index_start):
        indent = g_indent_unit * 5

        lines_new = []
        lines_new.append(
            f"{indent}<!--https://learn.microsoft.com/en-us/windows/win32/msi/property-reference-->\n"
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="string" Name="DisplayName" Value="{args.app_name}" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="string" Name="DisplayIcon" Value="[App.InstallFolder]{args.app_name}.exe" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="string" Name="DisplayVersion" Value="{g_fork_version}" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="string" Name="Publisher" Value="{args.manufacturer}" />\n'
        )
        # R-B2: InstallDate must be deterministic, NOT the wall-clock build day. A wall-clock date is a
        # DATE-granular non-determinism that PASSES an in-run double-build (both halves run the same
        # calendar day) yet breaks the recorded-SHA bar ACROSS days -- proven when a Jul-2 vs Jul-3
        # rebuild of byte-identical source diverged here, and here alone. Derive it from
        # SOURCE_DATE_EPOCH. (Windows Installer still records the REAL install
        # date into the ARP key when the user installs; this static value is only the build stamp.)
        installDate = _reproducible_utc_date("%Y%m%d")
        lines_new.append(
            f'{indent}<RegistryValue Type="string" Name="InstallDate" Value="{installDate}" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="string" Name="InstallLocation" Value="[App.InstallFolder]" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="string" Name="InstallSource" Value="[InstallSource]" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="integer" Name="Language" Value="[ProductLanguage]" />\n'
        )

        # EstimatedSize in uninstall registry must be in KB.
        estimated_size_bytes = get_folder_size(dist_dir)
        estimated_size = max(1, (estimated_size_bytes + 1023) // 1024)
        lines_new.append(
            f'{indent}<RegistryValue Type="integer" Name="EstimatedSize" Value="{estimated_size}" />\n'
        )

        lines_new.append(
            f'{indent}<RegistryValue Type="expandable" Name="ModifyPath" Value="MsiExec.exe /X [ProductCode]" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="integer" Id="NoModify" Value="1" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="expandable" Name="UninstallString" Value="MsiExec.exe /X [ProductCode]" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="expandable" Name="QuietUninstallString" Value="MsiExec.exe /qn /X [ProductCode]" />\n'
        )

        vs = g_version.split(".")
        major, minor, build = vs[0], vs[1], vs[2]
        lines_new.append(
            f'{indent}<RegistryValue Type="string" Name="Version" Value="{g_version}" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="integer" Name="VersionMajor" Value="{major}" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="integer" Name="VersionMinor" Value="{minor}" />\n'
        )
        lines_new.append(
            f'{indent}<RegistryValue Type="integer" Name="VersionBuild" Value="{build}" />\n'
        )

        # Our launch condition and, from 1.5.0 on, the original's .exe recognize an MSI installation by this.
        lines_new.append(
            f'{indent}<RegistryValue Type="integer" Name="WindowsInstaller" Value="1" />\n'
        )
        for k, v in g_arpsystemcomponent.items():
            if "v" in v:
                t = v["t"] if "t" in v is None else "string"
                lines_new.append(
                    f'{indent}<RegistryValue Type="{t}" Name="{k}" Value="{v["v"]}" />\n'
                )

        for i, line in enumerate(lines_new):
            lines.insert(index_start + i + 1, line)
        return lines

    return gen_content_between_tags(
        "Package/Components/Regs.wxs",
        "<!--$ArpStart$-->",
        "<!--$ArpEnd$-->",
        func,
    )


def gen_custom_ARPSYSTEMCOMPONENT(args, dist_dir):
    try:
        custom_arp = json.loads(args.custom_arp)
        g_arpsystemcomponent.update(custom_arp)
    except json.JSONDecodeError as e:
        print(f"Failed to decode custom arp: {e}")
        return False

    if args.arp:
        return gen_custom_ARPSYSTEMCOMPONENT_True(args, dist_dir)
    else:
        return gen_custom_ARPSYSTEMCOMPONENT_False(args)

def gen_content_between_tags(filename, tag_start, tag_end, func):
    target_file = Path(sys.argv[0]).parent.joinpath(filename)
    lines, index_start = read_lines_and_start_index(target_file, tag_start, tag_end)
    if lines is None:
        return False

    func(lines, index_start)

    with open(target_file, "w", encoding="utf-8") as f:
        f.writelines(lines)

    return True


def prepare_resources():
    icon_src = Path(sys.argv[0]).parent.joinpath("../icon.ico")
    icon_dst = Path(sys.argv[0]).parent.joinpath("Package/Resources/icon.ico")
    if icon_src.exists():
        icon_dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(icon_src, icon_dst)
        return True
    else:
        # unreachable
        print(f"Error: icon.ico not found in {icon_src}")
        return False


def init_global_vars(dist_dir, app_name):
    dist_app = dist_dir.joinpath(app_name + ".exe")

    def read_process_output(args):
        process = subprocess.Popen(
            f"{dist_app} {args}",
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            shell=True,
        )
        output, _ = process.communicate()
        return output.decode("utf-8").strip()

    global g_version
    global g_fork_version
    global g_build_date
    identity = runpy.run_path(str(REPO_ROOT / "scripts/package-identity.py"))["load"](REPO_ROOT)
    # The package must not name a release that its application does not.
    for option, field in (("--version", "base_version"), ("--fork-version", "fork_version")):
        reported = read_process_output(option)
        if reported != identity[field]:
            print(f"Error: {dist_app} {option} reports {reported!r}, not {identity[field]!r}")
            return False
    g_version = identity["msi_version"]
    g_fork_version = identity["fork_version"]

    g_build_date = read_process_output("--build-date")
    build_date_pattern = re.compile(r"\d{4}-\d{2}-\d{2} \d{2}:\d{2}")
    if not build_date_pattern.match(g_build_date):
        print(f"Error: build date {g_build_date} not found in {dist_app}")
        return False

    return True


def write_license_page():
    """The page that setup shows: what this is, and LICENCE as it lies in the repository."""
    about = f"""{MAKER}

This is a changed version of RustDesk, {ORIGINAL_URL}, Copyright \u00a9 Purslane Ltd. and contributors. It does not belong to the RustDesk project and is not endorsed by it.

You may use, change and pass on this program under the GNU Affero General Public License, which follows. There is no warranty. The source code is at {SOURCE_URL}.


"""
    text = about + (REPO_ROOT / "LICENCE").read_text(encoding="utf-8")
    for special in "\\{}":
        text = text.replace(special, "\\" + special)
    # RTF is ASCII. It names other characters by their number, with a replacement for old readers.
    text = "".join(c if ord(c) < 128 else f"\\u{ord(c)}?" for c in text)
    page = "{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Tahoma;}}\\f0\\fs16\n" + text.replace("\n", "\\par\n") + "}\n"
    Path(sys.argv[0]).parent.joinpath("Package/License.rtf").write_text(page, encoding="ascii", newline="\n")


def replace_component_guids_in_wxs():
    langs_dir = Path(sys.argv[0]).parent.joinpath("Package")
    for file_path in langs_dir.glob("**/*.wxs"):
        with open(file_path, "r", encoding="utf-8") as f:
            lines = f.readlines()

        # <Component Id="Product.Registry.DefaultIcon" Guid="6DBF2690-0955-4C6A-940F-634DDA503F49">
        for i, line in enumerate(lines):
            match = re.search(r'Component.+Guid="([^"]+)"', line)
            if match:
                # Deterministic re-stamp = uuid5 of (app_name + the template's original GUID): re-brands
                # each hardcoded component uniquely for a RENAMED fork (this runs only when app_name !=
                # "RustDesk"), but a same-version rebuild stays byte-identical (R-B2) -- uuid4() randomized
                # it every build. (Dead for the default app_name="RustDesk" build, but fixed so a rebrand
                # stays reproducible and no uuid4 lingers in the .msi generator.)
                new_guid = uuid.uuid5(uuid.NAMESPACE_OID, app_name + ":" + match.group(1))
                lines[i] = re.sub(r'Guid="[^"]+"', lambda m: f'Guid="{new_guid}"', line)

        with open(file_path, "w", encoding="utf-8") as f:
            f.writelines(lines)


if __name__ == "__main__":
    parser = make_parser()
    args = parser.parse_args()

    app_name = args.app_name
    if not app_name_is_valid(app_name):
        print(
            "invalid --app-name: expected 1-64 ASCII letters, digits, or hyphens; "
            "the first character must be a letter and the last must be a letter or digit",
            file=sys.stderr,
        )
        sys.exit(-1)

    dist_dir = Path(sys.argv[0]).parent.joinpath(args.dist_dir).resolve()

    if not prepare_resources():
        sys.exit(-1)

    if not init_global_vars(dist_dir, app_name):
        sys.exit(-1)

    write_license_page()

    if not gen_pre_vars(args, dist_dir):
        sys.exit(-1)

    if app_name != "RustDesk":
        replace_component_guids_in_wxs()

    if not gen_custom_ARPSYSTEMCOMPONENT(args, dist_dir):
        sys.exit(-1)

    if not gen_auto_component(app_name, dist_dir):
        sys.exit(-1)

    if not gen_custom_dialog_bitmaps():
        sys.exit(-1)

    replace_app_name_in_langs(args.app_name)
