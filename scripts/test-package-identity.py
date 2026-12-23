#!/usr/bin/env python3
"""Check that every fork release updates every earlier one under each platform's own version order."""

import runpy
import tempfile
import unittest
from itertools import combinations
from pathlib import Path
from xml.etree import ElementTree

MODULE = runpy.run_path(str(Path(__file__).resolve().with_name("package-identity.py")))
identity = MODULE["identity"]
load = MODULE["load"]

# What hardened.1 to hardened.6 carry, all the same: the versions in use before this scheme.
FIRST_RELEASES = {"msi": "1.4.7.28333333", "debian": "1.4.7", "android": 2065}
# In release order, across each place where a digit is added or a component changes.
RELEASES = [
    "1.4.7-hardened.7", "1.4.7-hardened.8", "1.4.7-hardened.9", "1.4.7-hardened.10",
    "1.4.7-hardened.99", "1.4.7-hardened.100", "1.4.7-hardened.999",
    "1.4.8-hardened.1", "1.4.10-hardened.1", "1.4.64-hardened.999",
    "1.5.0-hardened.1", "1.10.0-hardened.1", "1.99.64-hardened.999",
    "2.0.0-hardened.1", "20.99.64-hardened.999",
]


def msi_order(version):
    """Windows Installer compares the first three fields and ignores a fourth."""
    return tuple(int(field) for field in version.split(".")[:3])


def debian_compare(left, right):
    """The algorithm of deb-version(7), without epochs."""

    def order(character):
        if character == "~":
            return -1
        return ord(character) if character.isalpha() else ord(character) + 256

    def compare_part(a, b):
        while a or b:
            while (a and not a[0].isdigit()) or (b and not b[0].isdigit()):
                first = order(a[0]) if a and not a[0].isdigit() else 0
                second = order(b[0]) if b and not b[0].isdigit() else 0
                if first != second:
                    return first - second
                a, b = a[1:], b[1:]
            digits_a = a[:len(a) - len(a.lstrip("0123456789"))]
            digits_b = b[:len(b) - len(b.lstrip("0123456789"))]
            difference = int(digits_a or 0) - int(digits_b or 0)
            if difference:
                return difference
            a, b = a[len(digits_a):], b[len(digits_b):]
        return 0

    def split(version):
        upstream, _, revision = version.rpartition("-")
        return (upstream, revision) if upstream else (version, "")

    (upstream_a, revision_a), (upstream_b, revision_b) = split(left), split(right)
    return compare_part(upstream_a, upstream_b) or compare_part(revision_a, revision_b)


class PackageIdentityTest(unittest.TestCase):
    def test_exact_values(self):
        self.assertEqual(identity("1.4.7-hardened.7"), {
            "fork_version": "1.4.7-hardened.7",
            "base_version": "1.4.7",
            "debian_version": "1.4.7-hardened.7",
            "msi_version": "1.4.7007",
            "android_version_code": "104070007",
            "android_version_code:arm64-v8a": "104072007",
            "android_version_code:x86_64": "104074007",
        })

    def test_debian_comparison_follows_the_manual(self):
        ordered = ["1.0~~", "1.0~~a", "1.0~", "1.0", "1.0-1", "1.0a", "1.0+b", "1.2", "1.10"]
        for older, newer in combinations(ordered, 2):
            self.assertLess(debian_compare(older, newer), 0, (older, newer))
            self.assertGreater(debian_compare(newer, older), 0, (older, newer))
        self.assertEqual(debian_compare("1.0-0", "1.0"), 0)

    def test_every_release_updates_the_first_six(self):
        for release in RELEASES:
            new = identity(release)
            self.assertGreater(msi_order(new["msi_version"]), msi_order(FIRST_RELEASES["msi"]))
            self.assertGreater(debian_compare(new["debian_version"], FIRST_RELEASES["debian"]), 0)
            self.assertGreater(int(new["android_version_code:arm64-v8a"]), FIRST_RELEASES["android"])

    def test_every_release_updates_every_earlier_one(self):
        for older, newer in combinations(RELEASES, 2):
            old, new = identity(older), identity(newer)
            with self.subTest(older=older, newer=newer):
                self.assertLess(msi_order(old["msi_version"]), msi_order(new["msi_version"]))
                self.assertLess(debian_compare(old["debian_version"], new["debian_version"]), 0)
                for field in new:
                    if field.startswith("android_version_code"):
                        self.assertLess(int(old[field]), int(new[field]), field)

    def test_later_base_updates_a_plain_debian_version_of_an_earlier_base(self):
        self.assertLess(debian_compare("1.4.7-hardened.999", "1.4.8"), 0)

    def test_platform_limits_hold_at_the_largest_version(self):
        largest = identity("20.99.64-hardened.999")
        major, minor, build = msi_order(largest["msi_version"])
        self.assertTrue(major <= 255 and minor <= 255 and build <= 65535)
        for field, value in largest.items():
            if field.startswith("android_version_code"):
                self.assertLessEqual(int(value), 2100000000, field)

    def test_versions_outside_the_limits_are_refused(self):
        for version in ("21.0.0-hardened.1", "1.100.0-hardened.1", "1.4.65-hardened.1",
                        "1.4.7-hardened.1000"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                identity(version)

    def test_malformed_versions_are_refused(self):
        for version in ("", "1.4.7", "1.4-hardened.1", "1.4.7-hardened.0", "1.4.7-hardened.01",
                        "1.04.7-hardened.1", "0.4.7-hardened.1", "1.4.7-hardened.7 ",
                        "1.4.7-hardened.7\n", "1.4.7-hardened.\u0667", "v1.4.7-hardened.7",
                        "1.4.7-hardened.7.1", "1.4.7+hardened.7"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                identity(version)

    def test_file_must_hold_exactly_one_line(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "FORK_VERSION"
            path.write_bytes(b"1.4.7-hardened.7\n")
            self.assertEqual(load(directory)["fork_version"], "1.4.7-hardened.7")
            for contents in (b"", b"1.4.7-hardened.7", b"1.4.7-hardened.7\r\n",
                             b"1.4.7-hardened.7\n\n", b"1.4.7-hardened.7\nother\n", b"\xff\n"):
                path.write_bytes(contents)
                with self.subTest(contents=contents), self.assertRaises(ValueError):
                    load(directory)
            path.unlink()
            with self.assertRaises(ValueError):
                load(directory)


class WindowsComponents(unittest.TestCase):
    """An update installs its components first, and then Windows removes those that only the version before has."""

    PACKAGE = Path(__file__).resolve().parents[1] / "res/msi"

    def test_a_file_has_the_same_code_in_every_release(self):
        code = runpy.run_path(str(self.PACKAGE / "preprocess.py"))["component_guid"]
        for path in ("data/flutter_assets/AssetManifest.bin", "Data/flutter_assets/assetmanifest.bin"):
            self.assertEqual(str(code("RustDesk", path)), "726ef79e-54e3-52df-8fb9-714a2ad94469")
        self.assertEqual(str(code("RustDesk", "librustdesk.dll")), "76fab8ec-be08-55a1-824a-ce555f85320f")

    def test_no_two_components_own_the_same_registry_value(self):
        owners = {}

        def visit(element, component, key):
            tag = element.tag.split("}")[-1]
            if tag == "Component":
                component = element.get("Id")
            if tag == "RegistryKey" or (tag == "RegistryValue" and element.get("Key")):
                key = (element.get("Root"), element.get("Key"))
            if tag == "RegistryValue":
                owners.setdefault((*key, element.get("Name")), set()).add(component)
            for child in element:
                visit(child, component, key)

        for description in sorted((self.PACKAGE / "Package").rglob("*.wxs")):
            visit(ElementTree.parse(description).getroot(), None, None)
        self.assertGreater(len(owners), 10)
        self.assertEqual({value: names for value, names in owners.items() if len(names) > 1}, {})


if __name__ == "__main__":
    unittest.main()
