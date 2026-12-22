#!/usr/bin/env python3
"""Authenticate every file of the Visual Studio layout by its own signature (R-B12).

NOT ACCEPTED YET: its review found files that it should refuse. Nothing in the repository relies on it.

windows-vs-layout.tsv takes its digests from Microsoft's catalog, and the catalog's signature does not
verify. So each file has to prove its origin itself. Run this when the manifest changes, on a machine without
network access:

    authenticate-windows-vs-layout.py --layout vs-buildtools.layout.tar --certificates CERTIFICATES.pem \\
        --olefile olefile-0.47-py2.py3-none-any.whl --dotnet-releases releases.json --output RECORD.tsv

CERTIFICATES.pem holds the roots of ROOT_SHA256 and the intermediate certificates that packages do not carry.
Only the roots are trusted. They were compared with the pinned Windows medium, not with the host that served the
layout: they are in SystemCertificates/ROOT of the SOFTWARE hive in image 2 of its sources/boot.wim.

The checks for each file:

- the digest in the signature is the digest of the file; for a package, of every part in it;
- the signature is valid, and its certificate is for code signing and leads to one of ROOT_SHA256;
- a trusted time stamp shows that the certificates were valid when it was made;
- the signer is Microsoft;
- the product and version inside the file are those of the catalog entry, because an old file also has a valid
  signature.

The two .NET archives are unsigned. Their SHA-512 must be in .NET's release metadata. Every file of the Windows SDK
must also be in the list of sizes and SHA-1 digests inside the signed winsdksetup.exe.

Not checked: revocation, and the catalog and channel manifest. They tell the installer which of these files to run
and how.
"""

import argparse
import base64
import collections
import datetime
import hashlib
import io
import json
import os
import re
import struct
import sys
import tarfile
import urllib.parse
import xml.etree.ElementTree as ElementTree
import zipfile
import zlib

from cryptography import x509
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import ec, padding, rsa

# Microsoft's product roots of 1997, 2001, 2010, 2011 and 2014 (time stamps). The medium also carries development
# and test roots, in the stores FlightRoot and TestSignRoot. They must never count.
ROOT_SHA256 = {
    "f38406e540d7a9d90cb4a9479299640ffb6df9e224ecc7a01c0d9558d8dad77d",
    "885de64c340e3ea70658f01e1145f957fcda27aabeea1ab9faa9fdb0102d4077",
    "df545bf919a2439c36983b54cdfc903dfa4f37d3996d8d84b4c31eec6f3c163e",
    "847df6a78497943f27fc72eb93f9a637320a02b561d0a91b09e87a7807ed7c61",
    "65af95f4be86847344634282f941b2e605063ef0c8542f014ca088d182109e4f",
}
CODE_SIGNING = "1.3.6.1.5.5.7.3.3"
TIME_STAMPING = "1.3.6.1.5.5.7.3.8"
HASHES = {"1.3.14.3.2.26": "sha1", "2.16.840.1.101.3.4.2.1": "sha256", "2.16.840.1.101.3.4.2.2": "sha384",
          "2.16.840.1.101.3.4.2.3": "sha512"}
ALGORITHMS = {"sha1": hashes.SHA1, "sha256": hashes.SHA256, "sha384": hashes.SHA384, "sha512": hashes.SHA512}
# These have a valid signature for other contents. Only the list in winsdksetup.exe vouches for them.
SDK_LIST_ONLY = {
    "Application Verifier x64 External Package (OnecoreUAP)-x64_en-us.msi",
    "Application Verifier x86 External Package (OnecoreUAP)-x86_en-us.msi",
    "WinAppDeploy-x86_en-us.msi",
}
# File versions, read on 2026-12-22, of programs whose version is not that of their catalog entry.
OTHER_VERSIONS = {
    "VSInitializer.exe": "17.14.40140.49182",
    "MicrosoftEdgeWebView2RuntimeInstallerX64.exe": "1.3.195.39",
    "WinSdkInstaller.exe": "17.0.32505.113",
    "winsdksetup.exe": "10.1.22621.5040",
}
UNSIGNED = {"Catalog.json", "ChannelManifest.json"}
OURS = "Response.json"  # written by windows-vs-layout.py
DSIG = "{http://www.w3.org/2000/09/xmldsig#}"
SIGNATURE_PARTS = "package/services/digital-signature/"


class Refused(Exception):
    pass


class OtherContents(Refused):
    """The signature is valid, but not for this file."""


def need(condition, reason):
    if not condition:
        raise Refused(reason)


# --- DER, X.509 and CMS

def item(data, offset=0):
    """Return tag, start and end of the content, and the end of one DER element."""
    tag, length, start = data[offset], data[offset + 1], offset + 2
    if length & 0x80:
        count = length & 0x7F
        need(0 < count <= 4, "unsupported DER length")
        length, start = int.from_bytes(data[start:start + count], "big"), start + count
    need(start + length <= len(data), "truncated DER element")
    return tag, start, start + length


def children(data):
    """Yield (tag, content, whole element) for the elements in a constructed value."""
    offset = 0
    while offset < len(data):
        tag, start, end = item(data, offset)
        yield tag, data[start:end], data[offset:end]
        offset = end


def content(data):
    _, start, end = item(data)
    return data[start:end]


def oid(data):
    values, value = [], 0
    for byte in data:
        value = value << 7 | byte & 0x7F
        if not byte & 0x80:
            values.append(value)
            value = 0
    first = min(values[0] // 40, 2)
    return ".".join(map(str, [first, values[0] - 40 * first, *values[1:]]))


def check_signature(key, signature, data, algorithm):
    try:
        if isinstance(key, rsa.RSAPublicKey):
            key.verify(signature, data, padding.PKCS1v15(), ALGORITHMS[algorithm]())
        elif isinstance(key, ec.EllipticCurvePublicKey):
            key.verify(signature, data, ec.ECDSA(ALGORITHMS[algorithm]()))
        else:
            raise Refused("unsupported key type")
    except InvalidSignature:
        raise Refused("the signature is wrong") from None


def check_chain(leaf, others, roots, when, usage):
    """Follow the issuers of one certificate to a pinned root, all valid at one moment."""
    usages = leaf.extensions.get_extension_for_class(x509.ExtendedKeyUsage).value
    need(usage in {entry.dotted_string for entry in usages}, f"the certificate is not for {usage}")
    certificate = leaf
    for _ in range(6):
        need(certificate.not_valid_before <= when <= certificate.not_valid_after,
             f"a certificate was not valid on {when:%Y-%m-%d}: {certificate.subject.rfc4514_string()}")
        for issuer in roots + others:
            if issuer.subject != certificate.issuer:
                continue
            try:
                check_signature(issuer.public_key(), certificate.signature, certificate.tbs_certificate_bytes,
                                certificate.signature_hash_algorithm.name)
            except Refused:
                continue
            if issuer in roots:
                need(issuer.not_valid_before <= when <= issuer.not_valid_after, "the root was not valid then")
                return
            constraints = issuer.extensions.get_extension_for_class(x509.BasicConstraints).value
            need(constraints.ca, "an issuer is not a certificate authority")
            certificate = issuer
            break
        else:
            raise Refused(f"no pinned root signed {certificate.issuer.rfc4514_string()}")
    raise Refused("the certificate chain is too long")


def signed_data(data):
    """Split one CMS SignedData into its content type, content, certificates and only signer."""
    outer = list(children(content(data)))
    need(oid(outer[0][1]) == "1.2.840.113549.1.7.2", "not a SignedData")
    parts = list(children(content(outer[1][1])))
    inner = list(children(parts[2][1]))
    value = content(inner[1][1]) if len(inner) > 1 else b""
    certificates = []
    for tag, body, _ in parts[3:]:
        if tag == 0xA0:
            certificates = [x509.load_der_x509_certificate(whole) for kind, _, whole in children(body) if kind == 0x30]
    signers = list(children(parts[-1][1]))
    need(parts[-1][0] == 0x31 and len(signers) == 1, "not exactly one signer")
    return oid(inner[0][1]), value, certificates, signers[0][1]


def check_signer(signer, certificates, value, content_type):
    """Check one SignerInfo over a content; return its certificate, signature and unsigned attributes."""
    parts = list(children(signer))
    need(parts[1][0] == 0x30, "the signer is not named by issuer and serial number")
    issuer, serial = list(children(parts[1][1]))[:2]
    matches = [certificate for certificate in certificates
               if certificate.serial_number == int.from_bytes(serial[1], "big")
               and certificate.issuer.public_bytes() == issuer[2]]
    need(len(matches) >= 1, "the signer's certificate is missing")
    algorithm = HASHES[oid(next(children(parts[2][1]))[1])]
    need(parts[3][0] == 0xA0, "the signature has no signed attributes")
    attributes = {}
    for _, attribute, _ in children(parts[3][1]):
        name, values = list(children(attribute))
        attributes[oid(name[1])] = [entry for entry in children(values[1])]
    digest = attributes["1.2.840.113549.1.9.4"][0][1]
    need(digest == hashlib.new(algorithm, value).digest(), "the signed attributes have another digest")
    if content_type:
        need(oid(attributes["1.2.840.113549.1.9.3"][0][1]) == content_type, "the signed content type differs")
    whole = parts[3][2]
    signature = parts[5][1]
    check_signature(matches[0].public_key(), signature, b"\x31" + whole[1:], algorithm)
    unsigned = {}
    for tag, body, _ in parts[6:]:
        if tag == 0xA1:
            for _, attribute, _ in children(body):
                name, values = list(children(attribute))
                unsigned[oid(name[1])] = list(children(values[1]))
    return matches[0], signature, unsigned, attributes


def asn1_time(tag, data):
    text = data.decode("ascii").rstrip("Z").split(".")[0]
    return datetime.datetime.strptime(text, "%y%m%d%H%M%S" if tag == 0x17 else "%Y%m%d%H%M%S")


def token_time(token, signature, roots):
    """Check an RFC 3161 time stamp over a signature value and return its time."""
    kind, value, certificates, signer = signed_data(token)
    need(kind == "1.2.840.113549.1.9.16.1.4", "not a time stamp")
    fields = list(children(content(value)))
    imprint = list(children(fields[2][1]))
    algorithm = HASHES[oid(next(children(imprint[0][1]))[1])]
    need(imprint[1][1] == hashlib.new(algorithm, signature).digest(), "the time stamp is for another signature")
    when = asn1_time(fields[4][0], fields[4][1])
    leaf, _, _, _ = check_signer(signer, certificates, value, kind)
    check_chain(leaf, certificates, roots, when, TIME_STAMPING)
    return when


def check_microsoft(leaf):
    names = [entry.value for entry in leaf.subject.get_attributes_for_oid(x509.NameOID.ORGANIZATION_NAME)]
    need(names == ["Microsoft Corporation"], f"signed by {names}")
    return leaf.subject.get_attributes_for_oid(x509.NameOID.COMMON_NAME)[0].value


def check_authenticode(signature, digest_of, roots, intermediates):
    """Check an Authenticode signature; digest_of(algorithm) computes the digest of the file."""
    kind, value, certificates, signer = signed_data(signature)
    need(kind == "1.3.6.1.4.1.311.2.1.4", "not an Authenticode signature")
    leaf, raw, unsigned, _ = check_signer(signer, certificates, value, kind)
    certificates = certificates + intermediates
    if "1.3.6.1.4.1.311.3.3.1" in unsigned:
        when = token_time(unsigned["1.3.6.1.4.1.311.3.3.1"][0][2], raw, roots)
    else:
        need("1.2.840.113549.1.9.6" in unsigned, "the signature has no time stamp")
        stamper, _, _, attributes = check_signer(unsigned["1.2.840.113549.1.9.6"][0][1], certificates, raw, None)
        tag, body, _ = attributes["1.2.840.113549.1.9.5"][0]
        when = asn1_time(tag, body)
        check_chain(stamper, certificates, roots, when, TIME_STAMPING)
    check_chain(leaf, certificates, roots, when, CODE_SIGNING)
    signer = check_microsoft(leaf)
    message = list(children(list(children(value))[1][1]))
    algorithm = HASHES[oid(next(children(message[0][1]))[1])]
    if message[1][1] != digest_of(algorithm):
        raise OtherContents("the signature is for another file")
    return algorithm, signer, leaf, when


# --- File formats

def pe_signature(data):
    header = struct.unpack_from("<I", data, 0x3C)[0]
    need(data[:2] == b"MZ" and data[header:header + 4] == b"PE\0\0", "not a PE file")
    optional = header + 24
    directory = optional + (112 if struct.unpack_from("<H", data, optional)[0] == 0x20B else 96) + 32
    offset, size = struct.unpack_from("<II", data, directory)
    need(offset and offset + size == len(data), "the signature is not at the end of the file")
    length = struct.unpack_from("<I", data, offset)[0]
    need(length == size, "the file has more than one signature")

    def digest(algorithm):
        value = hashlib.new(algorithm, data[:optional + 64])
        value.update(data[optional + 68:directory])
        value.update(data[directory + 8:offset])
        return value.digest()
    return data[offset + 8:offset + length], digest


def cab_signature(data):
    need(data[:4] == b"MSCF" and struct.unpack_from("<H", data, 30)[0] & 4, "not a signed cabinet")
    need(struct.unpack_from("<H", data, 36)[0] == 20, "the cabinet reserves another size for its signature")
    offset, size = struct.unpack_from("<II", data, 44)
    need(offset and offset + size == len(data), "the signature is not at the end of the cabinet")

    def digest(algorithm):
        value = hashlib.new(algorithm, data[:4])
        value.update(data[8:34])
        value.update(data[56:60])
        value.update(data[60:offset])
        return value.digest()
    return data[offset:], digest


def msi_signature(ole):
    own = ("\x05DigitalSignature", "\x05MsiDigitalSignatureEx")

    def kids(entry):
        chosen = [kid for kid in entry.kids if entry is not ole.root or kid.name not in own]
        return sorted(chosen, key=lambda kid: kid.name.encode("utf-16-le"))

    def class_id(entry):
        raw = bytes.fromhex(entry.clsid.replace("-", "") or "0" * 32)
        return raw[3::-1] + raw[5:3:-1] + raw[7:5:-1] + raw[8:]

    def metadata(entry, value):
        """Names, sizes, class identifiers and times, which the digest of the contents leaves out."""
        name = b"" if entry is ole.root else entry.name.encode("utf-16-le")
        value.update(name + (struct.pack("<I", entry.size) if entry.entry_type == 2 else class_id(entry)))
        value.update(struct.pack("<I", entry.dwUserFlags))
        if entry is not ole.root:
            value.update(struct.pack("<QQ", entry.createTime, entry.modifyTime))
        for kid in kids(entry):
            metadata(kid, value)

    def contents(entry, value):
        for kid in kids(entry):
            if kid.entry_type == 2:
                value.update(ole._open(kid.isectStart, kid.size).read())
            else:
                contents(kid, value)
        value.update(class_id(entry))

    def digest(algorithm):
        value = hashlib.new(algorithm)
        need(ole.exists(own[1]), "the signature leaves out the names in the MSI")
        extended = ole.openstream(own[1]).read()
        names = hashlib.new(algorithm)
        metadata(ole.root, names)
        need(extended == names.digest(), "the names or times in the MSI differ from the signed ones")
        value.update(extended)
        contents(ole.root, value)
        return value.digest()
    return ole.openstream(own[0]).read(), digest


def script_signature(data):
    text = data.decode("utf-16" if data[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8-sig")
    body, separator, block = text.partition("\r\n# SIG # Begin signature block\r\n")
    lines, end, rest = block.partition("# SIG # End signature block")
    need(separator and end and not rest.strip(), "the script has no signature at its end")
    signature = base64.b64decode("".join(line.removeprefix("# ") for line in lines.splitlines()))
    return signature, lambda algorithm: hashlib.new(algorithm, body.encode("utf-16-le")).digest()


def canonical(element_text):
    """Exclusive use: an element whose only namespace is the default one that it inherits."""
    text = re.sub(r"^<(\w+)", r'<\1 xmlns="http://www.w3.org/2000/09/xmldsig#"', element_text, count=1)
    return ElementTree.canonicalize(xml_data=text).encode("utf-8")


def relationships(data, chosen):
    """The OPC relationship transform: the chosen relationships, sorted, in canonical form."""
    name = "{http://schemas.openxmlformats.org/package/2006/relationships}Relationship"
    lines = []
    for entry in sorted(ElementTree.fromstring(data).iter(name), key=lambda node: node.get("Id")):
        if entry.get("Id") in chosen:
            attributes = dict(entry.attrib, TargetMode=entry.get("TargetMode", "Internal"))
            lines.append("<Relationship " + " ".join(f'{key}="{attributes[key]}"' for key in sorted(attributes)) + " />")
    text = ('<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            + "".join(lines) + "</Relationships>")
    return ElementTree.canonicalize(xml_data=text).encode("utf-8")


def package_signature(data, roots, intermediates):
    """Check the signature of an OPC package and that it covers every part."""
    archive = zipfile.ZipFile(io.BytesIO(data))
    names = archive.namelist()
    need(len({name.lower() for name in names}) == len(names), "a part exists twice")
    signatures = [name for name in names if name.endswith(".psdsxs")]
    need(len(signatures) == 1, f"the package has {len(signatures)} signatures")
    text = archive.read(signatures[0]).decode("utf-8-sig")
    root = ElementTree.fromstring(text)
    signed_text = re.findall(r"<SignedInfo.*?</SignedInfo>", text, re.S)
    need(len(signed_text) == 1, "ambiguous signed part")
    signed_text = canonical(signed_text[0])
    # Everything below comes from these bytes, whose signature is checked, and not from another SignedInfo.
    info = ElementTree.fromstring(signed_text)
    method = info.find(f"{DSIG}SignatureMethod").get("Algorithm")
    algorithm = {"http://www.w3.org/2001/04/xmldsig-more#rsa-sha256": "sha256",
                 "http://www.w3.org/2001/04/xmldsig-more#rsa-sha384": "sha384",
                 "http://www.w3.org/2001/04/xmldsig-more#rsa-sha512": "sha512"}.get(method)
    need(algorithm, f"unsupported signature method {method}")

    def digest(reference, value):
        name = reference.find(f"{DSIG}DigestMethod").get("Algorithm").rsplit("#", 1)[1]
        need(name in ("sha256", "sha384", "sha512"), f"unsupported digest {name}")
        return base64.b64decode(reference.find(f"{DSIG}DigestValue").text) == hashlib.new(name, value).digest()

    certificates = [x509.load_der_x509_certificate(base64.b64decode(node.text))
                    for node in root.iter(f"{DSIG}X509Certificate")]
    certificates += [x509.load_der_x509_certificate(archive.read(name)) for name in names if name.endswith(".cer")]
    raw = base64.b64decode(root.find(f"{DSIG}SignatureValue").text)
    leaf = None
    for certificate in certificates:
        try:
            check_signature(certificate.public_key(), raw, signed_text, algorithm)
            leaf = certificate
            break
        except Refused:
            continue
    need(leaf, "no certificate in the package fits its signature")
    objects = {re.search(r'\bId="([^"]+)"', entry).group(1): entry
               for entry in re.findall(r"<Object\b[^>]*\bId=.*?</Object>", text, re.S)}
    signed = info.findall(f"{DSIG}Reference")
    need(signed and all(entry.get("URI", "").startswith("#") for entry in signed), "unexpected signed reference")
    covered = set()
    for entry in signed:
        name = entry.get("URI")[1:]
        need(name in objects and digest(entry, canonical(objects[name])), f"the signed object {name} differs")
        node = ElementTree.fromstring(canonical(objects[name]))
        for reference in node.iter(f"{DSIG}Reference"):
            part = urllib.parse.unquote(reference.get("URI").split("?", 1)[0]).removeprefix("/")
            matches = [name for name in names if urllib.parse.unquote(name).lower() == part.lower()]
            need(len(matches) == 1, f"the signature names a missing part: {part}")
            value = archive.read(matches[0])
            chosen = {node.get("SourceId") for node in reference.iter() if node.tag.endswith("}RelationshipReference")}
            if chosen:
                every = {entry.get("Id") for entry in ElementTree.fromstring(value)}
                need({kind for kind in every - chosen} <= signature_relationships(value),
                     f"unsigned relationships in {part}")
                value = relationships(value, chosen)
            need(digest(reference, value), f"the part {part} differs from its signed digest")
            covered.add(matches[0])
    loose = [name for name in names if name not in covered and not name.endswith("/") and name != "[Content_Types].xml"
             and not name.startswith(SIGNATURE_PARTS)]
    need(not [name for name in loose if name != "_rels/.rels"], f"unsigned parts: {loose[:3]}")
    if "_rels/.rels" in loose:
        value = archive.read("_rels/.rels")
        need({entry.get("Id") for entry in ElementTree.fromstring(value)} <= signature_relationships(value),
             "unsigned relationships of the package")
    stamps = re.findall(r"<(?:\w+:)?EncodedTime>([^<]+)</", text)
    need(len(stamps) == 1, f"the package has {len(stamps)} time stamps")
    when = token_time(base64.b64decode(stamps[0]), raw, roots)
    check_chain(leaf, certificates + intermediates, roots, when, CODE_SIGNING)
    return archive, (algorithm, check_microsoft(leaf), leaf, when)


def signature_relationships(data):
    return {entry.get("Id") for entry in ElementTree.fromstring(data)
            if entry.get("Type", "").startswith("http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/")}


# --- What a file says about itself

def version_strings(data):
    found = {}
    for key in ("ProductName", "ProductVersion", "FileVersion", "OriginalFilename"):
        mark = (key + "\0").encode("utf-16-le")
        offset = data.find(mark)
        if offset >= 0:
            text = data[offset + len(mark):offset + len(mark) + 256].decode("utf-16-le", "ignore").lstrip("\0")
            found[key] = text.split("\0", 1)[0].strip()
    return found


def msi_strings(ole):
    """The string pool of an MSI and its Property table."""
    def plain(name):
        text = ""
        for char in name:
            code = ord(char)
            if 0x3800 <= code < 0x4840:
                code -= 0x3800
                for value in ([code & 63, code >> 6] if code < 0x1000 else [code - 0x1000]):
                    text += "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz._"[value]
            else:
                text += char
        return text
    streams = {plain(entry.name): entry for entry in ole.root.kids}

    def read(name):
        entry = streams["\u4840" + name]
        return ole._open(entry.isectStart, entry.size).read()
    pool, data = read("_StringPool"), read("_StringData")
    wide = struct.unpack_from("<H", pool, 2)[0] & 0x8000
    strings, offset, index = [""], 0, 4
    while index < len(pool):
        length, references = struct.unpack_from("<HH", pool, index)
        index += 4
        if length == 0 and references:
            # A string over 64 KiB: this entry holds the high word of its length, the next one the low word.
            length = (references << 16) + struct.unpack_from("<H", pool, index)[0]
            index += 4
        strings.append(data[offset:offset + length].decode("cp1252", "replace"))
        offset += length
    table, size = read("Property"), 3 if wide else 2
    rows = len(table) // (2 * size)
    numbers = [int.from_bytes(table[at:at + size], "little") for at in range(0, len(table), size)]
    return strings, {strings[numbers[row]]: strings[numbers[rows + row]] for row in range(rows)}


def cab_names(data):
    offset, count = struct.unpack_from("<I", data, 16)[0], struct.unpack_from("<H", data, 28)[0]
    names = []
    for _ in range(count):
        end = data.index(b"\0", offset + 16)
        names.append(data[offset + 16:end].decode("utf-8", "replace"))
        offset = end + 1
    return names


def sdk_list(data):
    """The payloads that the WiX bootstrapper of the Windows SDK names: path -> (size, SHA-1)."""
    header = struct.unpack_from("<I", data, 0x3C)[0]
    sections = header + 24 + struct.unpack_from("<H", data, header + 20)[0]
    for index in range(struct.unpack_from("<H", data, header + 6)[0]):
        section = sections + 40 * index
        if data[section:section + 8] == b".wixburn":
            fields = struct.unpack_from("<13I", data, struct.unpack_from("<I", data, section + 20)[0])
    offset, size = fields[6], fields[12]
    cabinet = data[offset:offset + size]
    need(cabinet[:4] == b"MSCF" and struct.unpack_from("<HHH", cabinet, 26)[0::2] == (1, 0), "unexpected container")
    start, blocks, method = struct.unpack_from("<IHH", cabinet, 36)
    need(method == 1, "unexpected compression of the container")
    unpacked = b""
    for _ in range(blocks):
        length = struct.unpack_from("<H", cabinet, start + 4)[0]
        need(cabinet[start + 8:start + 10] == b"CK", "damaged container")
        unpacked += zlib.decompressobj(-15, zdict=unpacked[-32768:]).decompress(cabinet[start + 10:start + 8 + length])
        start += 8 + length
    first = struct.unpack_from("<I", cabinet, 16)[0]
    length, begin = struct.unpack_from("<II", cabinet, first)
    need(cabinet[first + 16:first + 18] == b"0\0", "the container does not start with its manifest")
    manifest = ElementTree.fromstring(unpacked[begin:begin + length])
    return {entry.get("FilePath").replace("\\", "/").lower(): (int(entry.get("FileSize")), entry.get("Hash").lower())
            for entry in manifest if entry.tag.endswith("}Payload")}


# --- The layout

def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    for name in ("layout", "certificates", "olefile", "dotnet-releases", "output"):
        parser.add_argument(f"--{name}", required=True)
    arguments = parser.parse_args()
    sys.path.insert(0, arguments.olefile)
    import olefile

    with open(arguments.certificates, "rb") as stream:
        given = x509.load_pem_x509_certificates(stream.read())
    roots = [entry for entry in given if entry.fingerprint(hashes.SHA256()).hex() in ROOT_SHA256]
    trust = roots, [entry for entry in given if entry not in roots]
    need(len(roots) == len(ROOT_SHA256), "the certificate file lacks a pinned root")
    with open(arguments.dotnet_releases, encoding="utf-8") as stream:
        dotnet = {}
        for release in json.load(stream)["releases"]:
            for part in ("runtime", "aspnetcore-runtime", "windowsdesktop"):
                for entry in (release.get(part) or {}).get("files", ()):
                    dotnet[entry["hash"].lower()] = f"{release[part]['version']} {entry['name']}"
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "windows-vs-layout.tsv"), encoding="utf-8") as stream:
        pinned = {line.split("\t")[0]: line.split("\t")[2] for line in stream if not line.startswith("#")}

    records, problems, cabinets, pools = [], [], {}, {}
    with tarfile.open(arguments.layout) as archive:
        members = [member for member in archive.getmembers() if member.name != OURS]
        if sorted(member.name for member in members) != sorted(pinned):
            sys.exit("the layout does not have exactly the files of windows-vs-layout.tsv")
        catalog = json.load(archive.extractfile("Catalog.json"))
        entries = {}
        for package in catalog["packages"]:
            key = f"{package['id']},version={package['version']}"
            for field in ("chip", "language", "productArch", "machineArch"):
                if field in package:
                    key += f",{field.lower()}={package[field]}"
            entries[key.lower()] = package
        bootstrapper = next(member for member in members if member.name.endswith("/winsdksetup.exe"))
        sdk_folder = bootstrapper.name.rsplit("/", 1)[0] + "/"
        data = archive.extractfile(bootstrapper).read()
        check_authenticode(*pe_signature(data), *trust)
        listed = sdk_list(data)

        def identify(path, data):
            """Return the check that proved one file, its result, and its product and version."""
            folder, _, name = path.rpartition("/")
            package = entries.get(path.split("/", 1)[0].lower(), {})
            kind = name.rsplit(".", 1)[-1].lower()
            from_sdk = path.startswith(sdk_folder) and kind != "exe"
            if from_sdk:
                need(listed.get(path[len(sdk_folder):].lower()) == (len(data), hashlib.sha1(data).hexdigest()),
                     "the list in winsdksetup.exe has no such file")
            if kind == "zip":
                version = dotnet.get(hashlib.sha512(data).hexdigest())
                need(version, "the SHA-512 is not in .NET's release metadata")
                return "dotnet-metadata", None, version
            if kind in ("vsix", "opc"):
                opened, result = package_signature(data, *trust)
                if kind == "opc":
                    return "package", result, "Visual Studio Installer"
                said = json.loads(opened.read("manifest.json").decode("utf-8-sig"))
                need((said["id"].lower(), said["version"]) == (package["id"].lower(), package["version"]),
                     f"the package calls itself {said['id']} {said['version']}")
                return "package", result, f"{said['id']} {said['version']}"
            if kind == "msi":
                ole = olefile.OleFileIO(io.BytesIO(data))
                strings, properties = msi_strings(ole)
                identity = f"{properties['ProductName']} {properties['ProductVersion']}"
                need(from_sdk or properties["ProductVersion"] == package["productVersion"], f"it is {identity}")
                pools[path] = set(strings)
                try:
                    return "authenticode", check_authenticode(*msi_signature(ole), *trust), identity
                except OtherContents:
                    if from_sdk and name in SDK_LIST_ONLY:
                        return "sdk-list-only", None, identity
                    raise
            if kind == "cab":
                cabinets[path] = cab_names(data)
                return "authenticode", check_authenticode(*cab_signature(data), *trust), f"{len(cabinets[path])} files"
            if kind == "msu":
                update = re.search(r"KB\d+-x\d\d", name).group(0)
                need(any(update in entry for entry in cab_names(data)), f"it does not contain {update}")
                return "authenticode", check_authenticode(*cab_signature(data), *trust), update
            if kind == "ps1":
                return "authenticode", check_authenticode(*script_signature(data), *trust), "no version in the file"
            need(kind == "exe", "unknown kind of file")
            result = check_authenticode(*pe_signature(data), *trust)
            said = version_strings(data)
            expected = OTHER_VERSIONS.get(name) or package.get("version") or catalog["info"]["productDisplayVersion"]
            versions = said["FileVersion"], said["ProductVersion"]
            need(any(version == expected or version.startswith((expected + ".", expected + "+"))
                     or expected.startswith(version.split("+")[0] + ".") for version in versions),
                 f"it has the versions {versions}, not {expected}")
            return "authenticode", result, f"{said['ProductName']} {versions[0]}"

        for member in members:
            data = archive.extractfile(member).read()
            if hashlib.sha256(data).hexdigest() != pinned[member.name]:
                problems.append((member.name, "not the pinned file"))
            elif member.name not in UNSIGNED:
                try:
                    records.append([member.name, *identify(member.name, data)])
                except (Refused, KeyError, IndexError, ValueError, struct.error, x509.ExtensionNotFound) as error:
                    problems.append((member.name, repr(error)))
    # A cabinet has no version. It belongs to MSI files in its directory that name it and all of its files.
    for record in records:
        if record[0] in cabinets:
            folder, name = record[0].rsplit("/", 1)
            owners = [msi.rsplit("/", 1)[1] for msi, pool in pools.items()
                      if msi.rsplit("/", 1)[0] == folder and name in pool and set(cabinets[record[0]]) <= pool]
            if not owners:
                problems.append((record[0], "no MSI file describes this cabinet"))
            record[3] += " of " + ", ".join(sorted(owners))
    for path, reason in problems:
        print(f"REFUSED {path}: {reason}")
    if problems or len(records) + len(UNSIGNED) != len(pinned):
        sys.exit(f"{len(problems)} files were refused")
    with open(arguments.output, "x", encoding="utf-8") as stream:
        stream.write("# path, check, digest, signer, SHA-256 of its certificate, time stamp, product and version\n")
        for path, check, result, identity in sorted(records):
            signature = ["-"] * 4
            if result:
                algorithm, signer, leaf, when = result
                signature = [algorithm, signer, leaf.fingerprint(hashes.SHA256()).hex(), f"{when:%Y-%m-%d}"]
            stream.write("\t".join([path, check, *signature, identity]) + "\n")
    checks = collections.Counter(record[1] for record in records)
    print("VS_LAYOUT_AUTHENTIC=pass " + " ".join(f"{name}={count}" for name, count in sorted(checks.items()))
          + f" not-authenticated={len(UNSIGNED)}")


if __name__ == "__main__":
    main()
