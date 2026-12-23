#!/usr/bin/env python3
"""scripts/release with a repository of its own and a stand-in for GitHub: what it refuses, and that it only makes drafts."""

import contextlib
import datetime
import hashlib
import importlib.machinery
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest.mock

SCRIPTS = Path(__file__).resolve().parent
VERSION, TODAY = "1.4.7-hardened.7", datetime.date.today().isoformat()
CHANGELOG = f"# What changed\n\n## {VERSION} - {TODAY}\n\nNews: [notes](docs/N.md#a), [page](https://example.org/p).\n\n## 1.4.7-hardened.6 - 2026-07-14\n\nOld.\n"
# Knows the list of releases and "create" of a draft. Whatever else it is asked fails.
GITHUB = """#!/usr/bin/env python3
import hashlib, json, pathlib, sys
state = pathlib.Path(__file__).with_name("releases.json")
releases, words = json.loads(state.read_text()), sys.argv[1:]
if words[:2] == ["api", "--paginate"] and words[2] == "repos/owner/fork/releases?per_page=100" and words[3] == "--jq":
    print(*map(json.dumps, releases), sep="\\n")
elif words[:2] == ["release", "create"] and "--draft" in words and "--draft=false" not in words:
    option = lambda name: words[words.index(name) + 1]
    files = [pathlib.Path(word) for word in words[3:words.index("--repo")]]
    assets = [{"name": f.name, "digest": "sha256:" + hashlib.sha256(f.read_bytes()).hexdigest()} for f in files]
    releases.append({"tag_name": words[2], "draft": True, "target_commitish": option("--target"), "assets": assets,
                     "html_url": "https://draft", "body": pathlib.Path(option("--notes-file")).read_text()})
    state.write_text(json.dumps(releases))
else:
    sys.exit(f"unexpected: {words}")
"""


def digest(file):
    return hashlib.sha256(Path(file).read_bytes()).hexdigest()


class Release(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.tree, origin, programs = self.root / "tree", self.root / "origin", self.root / "bin"
        programs.mkdir()
        (programs / "gh").write_text(GITHUB)
        (programs / "gh").chmod(0o755)
        self.github = programs / "releases.json"
        self.github.write_text("[]")
        self.enterContext(unittest.mock.patch.dict(os.environ, {
            "PATH": f"{programs}:{os.environ['PATH']}", "HOME": str(self.root), "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_AUTHOR_NAME": "a", "GIT_AUTHOR_EMAIL": "a@example.org", "GIT_COMMITTER_NAME": "a",
            "GIT_COMMITTER_EMAIL": "a@example.org"}))
        subprocess.run(["git", "init", "-q", "--bare", origin], check=True)
        subprocess.run(["git", "init", "-q", "-b", "master", self.tree], check=True)
        self.git("config", "remote.origin.url", "https://github.com/owner/fork.git")
        self.git("config", f"url.{origin}.insteadOf", "https://github.com/owner/fork.git")
        loader = importlib.machinery.SourceFileLoader("release", str(SCRIPTS / "release"))
        self.release = importlib.util.module_from_spec(importlib.util.spec_from_loader("release", loader))
        loader.exec_module(self.release)
        load = self.release.load
        self.release.TREE = self.tree
        self.release.load = lambda name: SimpleNamespace(STORE=self.root, digest=digest) if name == "build" else load(name)
        (self.tree / "FORK_VERSION").write_text(VERSION + "\n")
        self.commit(CHANGELOG)
        self.git("push", "-q", "origin", "master")

    def git(self, *words):
        return subprocess.run(["git", *words], cwd=self.tree, check=True, stdout=subprocess.PIPE, text=True).stdout.strip()

    def commit(self, changelog):
        (self.tree / "CHANGELOG.md").write_text(changelog)
        self.git("add", ".")
        self.git("commit", "-q", "-m", "x")
        self.packages = self.root / f"packages/{VERSION}-{self.git('rev-parse', 'HEAD')[:12]}"
        self.packages.mkdir(parents=True)

    def package(self, ending, builds=2):
        file = self.packages / f"rustdesk-{VERSION}{ending}"
        file.write_text(ending)
        record = self.packages / "builds.json"
        known = json.loads(record.read_text()) if record.exists() else {}
        record.write_text(json.dumps({**known, file.name: {"sha256": digest(file), "builds": builds}}))
        return file

    def run_it(self, *words):
        """What it prints, and the reason if it refuses."""
        output, refusal = io.StringIO(), None
        with contextlib.redirect_stdout(output), unittest.mock.patch.object(sys, "argv", ["release", *words]):
            try:
                self.release.main()
            except SystemExit as error:
                refusal = str(error)
        return output.getvalue(), refusal

    def refuses(self, reason, *words):
        self.assertIn(reason, self.run_it(*words)[1] or "nothing was refused")
        self.assertEqual(json.loads(self.github.read_text()), [])

    def test_a_draft_has_the_packages_their_checksums_and_an_honest_text(self):
        self.package(".deb")
        self.package("-setup.exe", builds=1)
        output, refusal = self.run_it()
        self.assertIsNone(refusal)
        self.assertIn("nothing has been sent", output)
        self.assertEqual(json.loads(self.github.read_text()), [])

        output, refusal = self.run_it("--draft")
        self.assertIsNone(refusal)
        draft, = json.loads(self.github.read_text())
        self.assertEqual((draft["tag_name"], draft["draft"], draft["target_commitish"]),
                         (f"v{VERSION}", True, self.git("rev-parse", "HEAD")))
        names = [f"rustdesk-{VERSION}.deb", f"rustdesk-{VERSION}-setup.exe"]
        self.assertEqual([asset["name"] for asset in draft["assets"]], [*names, "SHA256SUMS"])
        notes = f"https://github.com/owner/fork/blob/{self.git('rev-parse', 'HEAD')}/docs/N.md#a"
        self.assertIn(f"News: [notes]({notes}), [page](https://example.org/p).", draft["body"])
        self.assertNotIn("Old.", draft["body"])
        self.assertRegex(draft["body"], r"\.deb` \| twice")
        self.assertRegex(draft["body"], r"-setup\.exe` \| once")
        self.assertIn("no package for: Android, arm64; Windows, x86_64, for administrators; Windows, x86_64, only to control others, without installation.", draft["body"])
        sums, = self.root.glob("releases/*/SHA256SUMS")
        subprocess.run(["sha256sum", "--check", "--strict", "--quiet", sums], cwd=self.packages, check=True)
        self.assertIn("already", self.run_it("--draft")[1])
        self.assertEqual(len(json.loads(self.github.read_text())), 1)

    def test_only_what_was_built_and_twice(self):
        self.refuses("no finished package")
        file = self.package(".deb", builds=1)
        self.refuses("built once", "--draft")
        self.package(".deb")
        file.write_text("another one")
        self.refuses("is not what scripts/build has made", "--draft")
        file.unlink()
        (self.packages / f"rustdesk-{VERSION}-arm64-v8a-TEST-KEY.apk").write_text("x")
        self.refuses("no finished package", "--draft")

    def test_only_a_commit_on_master(self):
        self.commit(CHANGELOG + "\n")
        self.package(".deb")
        self.refuses("is not on master", "--draft")
        self.git("push", "-q", "origin", "master")
        self.assertIsNone(self.run_it()[1])
        (self.tree / "CHANGELOG.md").write_text("x")
        self.refuses("commit your changes", "--draft")

    def test_only_a_new_version_with_its_changes(self):
        self.package(".deb")
        self.git("push", "-q", "origin", f"HEAD:refs/tags/v{VERSION}")
        self.refuses("raise FORK_VERSION", "--draft")
        self.git("push", "-q", "origin", f":refs/tags/v{VERSION}")
        for text, reason in ((CHANGELOG.replace(f"## {VERSION}", "### Soon"), "first heading"),
                             (CHANGELOG.replace(TODAY, "2999-01-01"), "in the future"),
                             (CHANGELOG.replace("hardened.6", "hardened.5"), "does not follow"),
                             (CHANGELOG.replace("1.4.7-hardened.6", "1.4.8-hardened.6"), "does not follow")):
            self.commit(text)
            self.git("push", "-q", "origin", "master")
            self.package(".deb")
            self.refuses(reason, "--draft")


if __name__ == "__main__":
    unittest.main()
