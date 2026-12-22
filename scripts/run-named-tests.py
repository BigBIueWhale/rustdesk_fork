#!/usr/bin/env python3
"""Build chosen cargo test targets and run exactly the tests that the given filters match.

Usage, only inside the focused-test container of the verifier VM:
    run-named-tests.py PACKAGE TARGETS FEATURES (FILTER... | --all) [+ PACKAGE ...]

A filter is a libtest substring filter. The run fails when a filter matches no test that can
run, when a chosen target contributes no test, or when the tests that libtest reports as run
are not exactly the tests that matched.
"""

import errno
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import sys
import time


SOURCE = Path("/source")
TARGET_DIR = Path("/cargo-target")
BUILD_SECONDS = 600
RUN_SECONDS = 120
LIST_SECONDS = 30
OUTPUT_LIMIT = 4 * 1024 * 1024
DIAGNOSTIC_LIMIT = 48 * 1024
# The launcher shows the last 240 lines of a failed run, so all repeated diagnostics share these.
REPEATED_LINES = 200
# Packages that are a workspace of their own, so that `--package` in the root cannot reach them.
OWN_WORKSPACES = {"rustdesk-privacy-cover": "libs/privacy_cover/Cargo.toml"}
LIB_KINDS = {"lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"}


class Failure(Exception):
    """A verdict, with the first lines of the foreign output that explains it."""

    def __init__(self, verdict, output=b""):
        super().__init__(verdict)
        self.output = output


def show(data):
    """Print foreign output, marked so that it cannot be read as one of this script's records."""
    for line in data.decode("utf-8", errors="replace").splitlines():
        print(f"| {line}", flush=False)
    sys.stdout.flush()


def run(arguments, directory, seconds, output):
    """Run one command in its own process group and write its output to a file."""
    with open(output, "xb") as stream:
        process = subprocess.Popen(arguments, cwd=directory, stdin=subprocess.DEVNULL,
                                   stdout=stream, stderr=subprocess.STDOUT,
                                   start_new_session=True)
        try:
            status = process.wait(timeout=seconds)
        except subprocess.TimeoutExpired:
            status = None
        # A test must not leave a child behind that could still write to this output.
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait()
    return status


def tail(path, limit):
    with open(path, "rb") as stream:
        stream.seek(0, os.SEEK_END)
        stream.seek(max(0, stream.tell() - limit))
        return stream.read(limit)


def digest(path):
    with open(path, "rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def require_offline():
    with socket.socket() as canary:
        try:
            canary.connect(("192.0.2.1", 9))
        except OSError as error:
            if error.errno != errno.ENETUNREACH:
                raise
        else:
            raise Failure("the offline canary connected")
    print("R-B10 canary: build confirmed network-isolated (offline compile stage).", flush=True)


def build(package, targets, features, log):
    """Return {target: (executable, package directory)} for the chosen test targets."""
    command = ["cargo", "test", "--offline", "--locked", "--package", package]
    if package in OWN_WORKSPACES:
        command += ["--manifest-path", OWN_WORKSPACES[package]]
    for target in targets:
        kind, _, name = target.partition(":")
        command += [f"--{kind}", name] if name else ["--lib"]
    if features != "-":
        command += ["--features", features]
    command += ["--no-run", "--message-format=json", "--color", "never"]
    started = time.monotonic()
    print(f"NAMED_TESTS_BUILD=started command={' '.join(command)}", flush=True)
    status = run(command, SOURCE, BUILD_SECONDS, log)
    errors, found, finished = [], {}, []
    with open(log, "rb") as stream:
        for line in stream:
            if not line.startswith(b'{"reason":'):
                continue
            message = json.loads(line)
            reason = message["reason"]
            if reason == "build-finished":
                finished.append(message["success"])
            elif reason == "compiler-message" and message["message"]["level"].startswith("error"):
                errors.append(message["message"].get("rendered") or message["message"]["message"])
            elif (reason == "compiler-artifact" and message["profile"]["test"]
                    and message["executable"]
                    and re.split(r"[ @#]", message["package_id"])[0] == package):
                kinds = set(message["target"]["kind"])
                name = "lib" if kinds & LIB_KINDS else f"{min(kinds)}:{message['target']['name']}"
                found.setdefault(name, []).append(
                    (Path(message["executable"]), Path(message["manifest_path"]).parent))
    if status != 0 or finished != [True]:
        # The first errors matter most: later ones are often their consequences.
        output = "\n".join(errors).encode("utf-8")[:DIAGNOSTIC_LIMIT] or tail(log, DIAGNOSTIC_LIMIT)
        show(output)
        raise Failure(f"the build failed: status={'timeout' if status is None else status} "
                      f"errors={len(errors)}", output)
    if set(found) != set(targets) or any(len(entries) != 1 for entries in found.values()):
        raise Failure(f"cargo built other test targets than the chosen ones: {sorted(found)}")
    print(f"NAMED_TESTS_BUILD=pass seconds={time.monotonic() - started:.0f}", flush=True)
    return {name: entries[0] for name, entries in found.items()}


def list_tests(executable, directory, output, *extra):
    if run([executable, "--list", "--format", "terse", *extra], directory,
           LIST_SECONDS, output) != 0:
        output = tail(output, DIAGNOSTIC_LIMIT)
        show(output)
        raise Failure(f"{executable.name} cannot list its tests", output)
    names = []
    for line in output.read_text(encoding="utf-8").splitlines():
        name, separator, kind = line.rpartition(": ")
        if not separator or kind not in ("test", "benchmark"):
            raise Failure(f"{executable.name} printed an unknown list entry: {line!r}")
        if kind == "test":
            names.append(name)
    if len(set(names)) != len(names):
        raise Failure(f"{executable.name} lists a test name twice")
    return set(names)


def execute(target, executable, directory, filters, runnable, ignored, work):
    """Run the matched tests of one executable and check libtest's own record of them."""
    record, output = work / "results", work / "output"
    before = digest(executable)
    status = run([executable, *filters, "--color", "never", "--test-threads=1",
                  "--logfile", record], directory, RUN_SECONDS, output)
    if digest(executable) != before:
        raise Failure(f"{target}: the test executable changed while it ran")
    results = {}
    if record.exists():
        for line in record.read_text(encoding="utf-8").splitlines():
            result, _, name = line.rpartition(" ")
            if name in results:
                raise Failure(f"{target}: libtest recorded {name} twice")
            results[name] = result
    ran = {name for name, result in results.items() if result == "ok"}
    skipped = {name for name, result in results.items() if result.startswith("ignored")}
    text = tail(output, OUTPUT_LIMIT)
    summary = re.findall(rb"^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored; 0 measured; ",
                         text, re.MULTILINE)
    for name in sorted(results):
        kind = "ok" if name in ran else "ignored" if name in skipped else "FAILED"
        print(f"NAMED_TEST={kind} target={target} name={name}")
    if (status != 0 or ran != runnable or skipped != ignored
            or summary != [(b"%d" % len(ran), b"%d" % len(skipped))]):
        show(text[-DIAGNOSTIC_LIMIT:])
        missing = sorted((runnable | ignored) - set(results))
        raise Failure(f"{target}: status={'timeout' if status is None else status} "
                      f"matched={len(runnable)} passed={len(ran)} "
                      f"failed={len(results) - len(ran) - len(skipped)} "
                      f"without_result={len(missing)} first_without_result={missing[:1]}",
                      # libtest explains its failures after this heading, at the end.
                      text[max(0, text.rfind(b"\nfailures:\n\n----")):])
    print(f"NAMED_TESTS_ARTIFACT=pass target={target} sha256={before} passed={len(ran)} "
          f"ignored={len(skipped)} unchanged=before-after", flush=True)


def run_group(number, arguments):
    """Build one package's targets and run its matched tests; return the counts."""
    if len(arguments) < 4:
        raise Failure("a group needs PACKAGE TARGETS FEATURES (FILTER... | --all)")
    package, targets, features = arguments[0], arguments[1].split(","), arguments[2]
    filters = [] if arguments[3:] == ["--all"] else arguments[3:]
    if len(set(targets)) != len(targets) or any(name.startswith("-") for name in filters):
        raise Failure("a target is repeated or a filter is an option")
    artifacts = build(package, targets, features, TARGET_DIR / f"named-tests-{number}.json")

    selected, matches = {}, {name: 0 for name in filters}
    for position, target in enumerate(targets):
        executable, directory = artifacts[target]
        work = TARGET_DIR / f"named-tests-{number}-{position}"
        work.mkdir(mode=0o700)
        tests = list_tests(executable, directory, work / "list")
        ignored = list_tests(executable, directory, work / "list-ignored", "--ignored")
        matched = {name for name in tests if not filters or any(f in name for f in filters)}
        for name in filters:
            hits = {test for test in tests if name in test}
            matches[name] += len(hits - ignored)
            print(f"NAMED_TESTS_FILTER target={target} filter={name} "
                  f"matched={len(hits - ignored)} ignored={len(hits & ignored)}")
        selected[target] = (matched - ignored, matched & ignored, work)
    unmatched = [name for name, count in matches.items() if count == 0]
    empty = [target for target, (runnable, _, _) in selected.items() if not runnable]
    if unmatched or empty:
        raise Failure(f"nothing to run for filters={unmatched} targets={empty}")

    # Run every target, so that one failure does not hide the results of the others.
    failures = []
    for target, (runnable, ignored, work) in selected.items():
        try:
            execute(target, *artifacts[target], filters, runnable, ignored, work)
        except Failure as failure:
            failures.append(failure)
    if failures:
        raise Failure("; ".join(map(str, failures)), b"\n".join(failure.output for failure in failures))
    passed = sum(len(entry[0]) for entry in selected.values())
    skipped = sum(len(entry[1]) for entry in selected.values())
    print(f"NAMED_TESTS_GROUP=pass package={package} targets={arguments[1]} features={features} "
          f"passed={passed} ignored={skipped}", flush=True)
    return passed, skipped


def main():
    if os.geteuid() == 0 or Path.cwd() != SOURCE:
        raise Failure("the runner needs the read-only source as an ordinary user")
    groups = [[]]
    for word in sys.argv[1:]:
        if word == "+":
            groups.append([])
        else:
            groups[-1].append(word)
    require_offline()
    os.environ.update(CARGO_BUILD_JOBS="2", CARGO_INCREMENTAL="0",
                      CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0")
    totals, failures = [0, 0], []
    for number, arguments in enumerate(groups):
        try:
            passed, skipped = run_group(number, arguments)
        except (Failure, OSError, ValueError) as failure:
            # Unreadable or undecodable output fails its own group, not the groups after it.
            print(f"NAMED_TESTS_GROUP=fail package={arguments[:1]} {failure!r}", flush=True)
            failures.append((arguments[:1], failure))
            continue
        totals = [totals[0] + passed, totals[1] + skipped]
    if failures:
        # The output of a later group may have pushed these out of the launcher's last lines.
        for package, failure in failures:
            lines = getattr(failure, "output", b"").splitlines()[:REPEATED_LINES // len(failures)]
            print(f"NAMED_TESTS_REPEATED package={package} lines={len(lines)}")
            show(b"\n".join(lines))
        raise Failure(" | ".join(f"{package}: {failure!r}" for package, failure in failures))
    print(f"NAMED_TESTS=pass groups={len(groups)} passed={totals[0]} ignored={totals[1]}", flush=True)


if __name__ == "__main__":
    try:
        main()
    except Failure as failure:
        sys.exit(f"NAMED_TESTS=fail {failure}")
