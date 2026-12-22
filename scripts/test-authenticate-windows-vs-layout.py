#!/usr/bin/env python3
"""Show that authenticate-windows-vs-layout.py refuses altered and misplaced files.

It changes files of the real layout in memory, so it needs the same inputs and is run with the authenticator:

    test-authenticate-windows-vs-layout.py --layout ... --certificates ... --olefile ... --dotnet-releases ...
"""

import importlib.util
import io
from pathlib import Path
import re
import sys
import zipfile

HERE = Path(__file__).resolve().parent


def flip(data, offset):
    return data[:offset] + bytes([data[offset] ^ 1]) + data[offset + 1:]


def repack(data, change=lambda name, value: value, *added):
    """Write a package again, with some parts changed (None removes a part) or added."""
    source, output = zipfile.ZipFile(io.BytesIO(data)), io.BytesIO()
    with zipfile.ZipFile(output, "w") as target:
        for name in source.namelist():
            value = change(name, source.read(name))
            if value is not None:
                target.writestr(name, value)
        for name, value in added:
            target.writestr(name, value)
    return output.getvalue()


def main():
    sys.dont_write_bytecode = True
    specification = importlib.util.spec_from_file_location("authenticate", HERE / "authenticate-windows-vs-layout.py")
    tool = importlib.util.module_from_spec(specification)
    specification.loader.exec_module(tool)
    layout = tool.Layout(tool.options().parse_args())

    def path(pattern):
        found = [name for name in layout.members if re.search(pattern, name)]
        if len(found) != 1:
            sys.exit(f"{len(found)} files match {pattern}")
        return found[0]

    def reason(name, data):
        try:
            layout.identify(name, data)
        except tool.FAILURES as error:
            return str(error) or repr(error)
        return None

    for name in layout.files():
        if name.lower().endswith(".msi"):
            layout.identify(name, layout.read(name))
    redist = r"^Microsoft\.VisualCpp\.Redist\.14,.*chip={}/{}"
    program, old_program = (path(redist.format(chip, r"VC_redist\.")) for chip in ("x64", "x86"))
    script = path(redist.format("x64", r".*\.ps1$"))
    debug, old_debug = (path(rf"RuntimeDebug\.14,.*chip={chip}.*\.msi$") for chip in ("x64", "x86"))
    cabinet, old_cabinet = (path(rf"RuntimeDebug\.14,.*chip={chip}.*\.cab$") for chip in ("x64", "x86"))
    update, other_update = path(r"Windows8\.1-KB2999226-x64\.msu$"), path(r"Windows8-RT-KB2999226-x64\.msu$")
    runtime, desktop = path(r"aspnetcore-runtime-x64\.zip$"), path(r"windowsdesktop-runtime-x64\.zip$")
    package, other_package = (path(rf"^Microsoft\.VisualStudio\.{name},") for name in ("ErrorList", "TextMateGrammars"))
    exception = path(r"/WinAppDeploy-x86_en-us\.msi$")
    installer, response = path(r"^vs_installer\.opc$"), layout.maker.RESPONSE
    read = {name: layout.read(name) for name in (
        program, old_program, script, debug, old_debug, cabinet, old_cabinet, update, other_update, runtime, desktop,
        package, other_package, exception, installer, response)}

    database = layout.olefile.OleFileIO(io.BytesIO(read[debug]))
    streams = [entry for entry in database.root.kids if entry.name[0] != "\x05"]
    largest = max(streams, key=lambda entry: entry.size)
    contents = (largest.isectStart + 1) * database.sector_size
    stream_name = read[debug].index(streams[0].name.encode("utf-16-le"))

    def older(name, value):
        return value.replace(b'"version":"17', b'"version":"16') if name == "manifest.json" else value

    def wrapped(name, value):
        """Put a second SignedInfo without references before the signed one."""
        if not name.endswith(".psdsxs"):
            return older(name, value)
        text = value.decode("utf-8-sig")
        signed = re.search(r"<SignedInfo.*?</SignedInfo>", text, re.S).group(0)
        false = re.sub(r"<Reference .*</Reference>", "", signed, flags=re.S)
        false = false.replace("<SignedInfo", '<d:SignedInfo xmlns:d="http://www.w3.org/2000/09/xmldsig#" '
                              'xmlns="http://www.w3.org/2000/09/xmldsig#"').replace("</SignedInfo>", "</d:SignedInfo>")
        return text.replace(signed, false + signed, 1).encode()

    def extra_object(name, value):
        return value.replace(b"</Signature>", b"<Object>x</Object></Signature>") if name.endswith(".psdsxs") else value

    def other_type(name, value):
        return value.replace(b'Extension="json" ContentType="', b'Extension="json" ContentType="x') \
            if name == "[Content_Types].xml" else value

    def other_origin(name, value):
        return b"x" if name == tool.ORIGIN else value

    cases = [
        ("program: one bit", program, flip(read[program], len(read[program]) // 3)),
        ("program: appended data", program, read[program] + b"x" * 8),
        ("program: data after its signature", program, read[program][:-1] + b"x"),
        ("program: the one for x86", program, read[old_program]),
        ("script: one character", script, read[script].replace(b"param", b"parbm", 1)),
        ("MSI: one bit of a stream", debug, flip(read[debug], contents)),
        ("MSI: a renamed stream", debug, flip(read[debug], stream_name)),
        ("MSI: the one for x86, same version", debug, read[old_debug]),
        ("MSI without own proof: one bit", exception, flip(read[exception], len(read[exception]) // 2)),
        ("cabinet: one bit", cabinet, flip(read[cabinet], len(read[cabinet]) // 3)),
        ("cabinet: the one for x86", cabinet, read[old_cabinet]),
        ("update: one bit", update, flip(read[update], len(read[update]) // 3)),
        ("update: the one for another Windows", update, read[other_update]),
        (".NET archive: one bit", runtime, flip(read[runtime], len(read[runtime]) // 3)),
        (".NET archive: the desktop one", runtime, read[desktop]),
        ("package: another version", package, repack(read[package], older)),
        ("package: another product", package, read[other_package]),
        ("package: a second SignedInfo", package, repack(read[package], wrapped)),
        ("package: a part removed", package, repack(read[package], lambda name, value: None
                                                    if name == "manifest.json" else value)),
        ("package: a part added", package,
         repack(read[package], lambda name, value: value, ("Contents/a.dll", b"x"))),
        ("package: a part added beside the signature", package,
         repack(read[package], lambda name, value: value, (tool.SIGNATURE_PARTS + "a.dll", b"x"))),
        ("package: a part twice in other case", package,
         repack(read[package], lambda name, value: value, ("Manifest.JSON", b"{}"))),
        ("package: another content type", package, repack(read[package], other_type)),
        ("package: an object added to the signature", package, repack(read[package], extra_object)),
        ("package: contents in the origin", package, repack(read[package], other_origin)),
        ("installer: one part changed", installer, repack(read[installer], lambda name, value: value + b" "
                                                          if name.endswith("version.json") else value)),
        ("our response file: another component", response, read[response].replace(b"VCTools", b"VCTool5")),
    ]
    failures = [f"refused the original: {name}: {reason(name, data)}" for name, data in read.items()
                if reason(name, data)]
    if reason(package, repack(read[package])):
        failures.append("refused a package that was only written again")
    for label, name, data in cases:
        why = reason(name, data)
        if data == read[name] or not why:
            failures.append(f"{'did not change' if data == read[name] else 'accepted'}: {label}")
        print(f"REFUSED {label}: {why}")
    for label, attribute, value in (("without the names of the signers", "SIGNERS", set()),
                                    ("without the names of the programs", "PROGRAMS", {})):
        kept = getattr(tool, attribute)
        setattr(tool, attribute, value)
        if not reason(program, read[program]):
            failures.append(f"accepted a program {label}")
        setattr(tool, attribute, kept)
    layout.trust = [], layout.trust[0] + layout.trust[1]
    if any(not reason(name, read[name]) for name in (program, script, debug, cabinet, update, package)):
        failures.append("accepted a file when Microsoft's roots were given, but not trusted")
    for failure in failures:
        print(f"FAIL {failure}")
    if failures:
        sys.exit(1)
    print(f"VS_LAYOUT_TRIAL=pass originals={len(read)} refused={len(cases)} without_trust=8")


if __name__ == "__main__":
    main()
