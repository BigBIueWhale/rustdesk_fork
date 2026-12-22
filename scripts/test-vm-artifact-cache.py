#!/usr/bin/env python3
"""The caches of the VM launcher make room for a new build, and only for that."""

import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

PROGRAM = Path(__file__).with_name("vm-artifact-cache.py")


class Cache(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name).resolve() / "cache"
        self.path.mkdir(mode=0o700)

    def build(self, number, commit=None, folder="linux-x86_64-peer", manifest="peer-manifest.json"):
        """An entry as the launcher leaves it: read-only, and called after the commit in its manifest."""
        name = f"{number:040x}"
        inside = self.path / name / folder
        (inside / "bundle/lib").mkdir(parents=True)
        (inside / "bundle/lib/program").write_text("program")
        (inside / "bundle/link").symlink_to("lib")
        if manifest:
            (inside / manifest).write_text(json.dumps({"context": {"source_commit": commit or name}}))
        for path in (inside / "bundle/lib", inside / "bundle", inside):
            path.chmod(0o500)
        self.addCleanup(lambda: [path.chmod(0o700) for path in (inside, inside / "bundle", inside / "bundle/lib") if path.exists()])
        os.utime(self.path / name, (number, number))
        return name

    def make_room(self):
        state = self.path.stat()
        return subprocess.run([sys.executable, "-I", "-S", PROGRAM, self.path, f"{state.st_dev}:{state.st_ino}"],
                              capture_output=True, text=True)

    def names(self):
        return sorted(os.listdir(self.path))

    def test_the_oldest_build_goes_when_the_cache_is_full(self):
        builds = [self.build(number) for number in range(1, 16)]
        self.assertEqual(self.make_room().returncode, 0)
        self.assertEqual(self.names(), builds)
        builds.append(self.build(16, folder="linux-x86_64-flutter-app", manifest="app-manifest.json"))
        result = self.make_room()
        self.assertEqual((result.returncode, self.names()), (0, builds[1:]), result.stderr)
        self.assertIn(builds[0], result.stdout)

    def test_a_build_that_a_run_holds_stays(self):
        builds = [self.build(number) for number in range(1, 17)]
        held = os.open(self.path / builds[0], os.O_RDONLY)
        try:
            fcntl.flock(held, fcntl.LOCK_SH)
            self.assertEqual(self.make_room().returncode, 0)
            self.assertEqual(self.names(), [builds[0], *builds[2:]])
        finally:
            os.close(held)

    def test_what_another_program_has_made_stays_and_the_new_build_waits(self):
        self.build(1, commit="0" * 40)
        self.build(2, folder="something-else")
        self.build(3, manifest=None)
        unfinished = f"{4:040x}"
        (self.path / unfinished).mkdir()
        (self.path / "notes").write_text("mine")
        (self.path / f"{5:040x}").symlink_to(self.path / unfinished)
        for number in range(6, 16):
            (self.path / f"other-{number}").mkdir()
        before = self.names()
        result = self.make_room()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("is full", result.stderr)
        self.assertEqual(self.names(), before)

    def test_another_folder_in_the_place_of_the_cache_is_refused(self):
        for number in range(1, 17):
            self.build(number)
        before = self.names()
        for arguments in ((self.path, "1:2"), (self.path / ".." / "cache", "1:2")):
            result = subprocess.run([sys.executable, "-I", "-S", PROGRAM, *arguments], capture_output=True)
            self.assertNotEqual(result.returncode, 0)
        self.path.chmod(0o755)
        self.assertNotEqual(self.make_room().returncode, 0)
        self.assertEqual(self.names(), before)


if __name__ == "__main__":
    unittest.main()
