#!/usr/bin/env python3
"""The tests that need what scripts/fast does not have: an X server, a sound server, files of another account, root.

    bash scripts/smoke-verifier-vm-authority.sh --native-tests [GROUP...]

Without a group all of them run. Most are ordinary tests of the crates, marked #[ignore] with the reason, and this
program gives each what it needs and a process of its own; x11_native_tests.py has the groups keys, contexts, focus,
screen and cursor. It ends with 0 if all passed, and shows the output of those that failed. The guest of the VM calls it
in this order: `build` in a container, `run` in a second one, `library STATE` in one for each state of the library XDO
that `build` made, and `root` in the guest itself.
"""

import contextlib
import ctypes
import importlib.util
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import time

X11_GROUPS = ("keys", "contexts", "focus", "screen", "cursor")
GROUPS = ("accounts", "x11", "capture", "whiteboard", "sound", "logind", *X11_GROUPS)
SOURCE = Path(__file__).resolve().parent.parent
MADE = Path(os.environ.get("NATIVE_TESTS_MADE", "/cargo-target/native"))  # What `build` leaves for the others.
XVFB = Path("/xvfb-root")
# group: (package, features, target, name of the program)
PROGRAMS = {
    "accounts": [("hbb_common", "", "--lib", "hbb_common"), ("scrap", "linux-pkg-config", "--lib", "scrap"),
                 ("hbb_common", "", "--test=receive_authority", "receive_authority"),
                 ("hbb_common", "", "--test=trusted_executable", "trusted_executable")],
    "logind": [("hbb_common", "", "--lib", "hbb_common")],
    "capture": [("scrap", "linux-pkg-config", "--lib", "scrap")],
    "x11": [("rustdesk", "linux-pkg-config", "--lib", "rustdesk"), ("arboard", "", "--lib", "arboard")],
    "sound": [("rustdesk", "linux-pkg-config", "--lib", "rustdesk")],
    "whiteboard": [("rustdesk", "linux-pkg-config,linux-whiteboard-lifecycle-probe",
                    "--example=linux_whiteboard_lifecycle_probe", "whiteboard")],
}
failed = []


def report(name, result, seconds=None, status=0):
    """`result` is a finished process, or nothing when it did not end in time."""
    if result and result.returncode == status:
        print(f"ok      {name}", flush=True)
        return
    failed.append(name)
    print(f"FAILED  {name}: " + (f"status {result.returncode}" if result else f"not finished after {seconds} s"))
    print((result.stdout if result else "").rstrip()[-20000:], flush=True)


def execute(name, command, environment=None, seconds=60, status=0):
    try:
        result = subprocess.run(command, env=environment, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True, errors="replace", timeout=seconds)
    except subprocess.TimeoutExpired:
        result = None
    report(name, result, seconds, status)


def tests(program, *filters, environment=None, seconds=60):
    """Run each ignored test whose name contains one of the filters, in a process of its own."""
    program = str(MADE / program)
    listed = subprocess.run([program, "--list", "--ignored", "--format", "terse", *filters], env=environment,
                            capture_output=True, text=True, check=True).stdout
    names = [line.removesuffix(": test") for line in listed.splitlines() if line.endswith(": test")]
    for wanted in filters:
        if not any(wanted in name for name in names):
            failed.append(wanted)
            print(f"FAILED  {wanted}: there is no such test")
    for name in names:
        execute(name, [program, "--exact", name, "--ignored", "--test-threads=1", "--show-output"], environment, seconds)


# ---- build

def cargo(command, *arguments):
    """Run cargo and return what it says about the things it made."""
    command = ["cargo", command, "--offline", "--locked", "--color", "never", *arguments,
               "--message-format", "json-render-diagnostics"]
    print("build", " ".join(command), flush=True)
    output = subprocess.run(command, cwd=SOURCE, stdout=subprocess.PIPE, text=True, check=True).stdout
    return [message for message in map(json.loads, output.splitlines()) if message["reason"] == "compiler-artifact"]


def build(groups):
    MADE.mkdir()
    os.environ.update(CARGO_BUILD_JOBS="4", CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="0",
                      CARGO_PROFILE_TEST_DEBUG="0")
    for package, features, target, name in dict.fromkeys(entry for group in groups for entry in PROGRAMS.get(group, ())):
        example = target.startswith("--example")
        made = [message["executable"] for message in cargo(
            "build" if example else "test", "--package", package, target, *([] if example else ["--no-run"]),
            *(["--features", features] if features else [])) if message["executable"] and package in message["package_id"]]
        shutil.copy2(made[-1], MADE / name)
    if "x11" in groups:
        # The production library with hooks that some tests use to delay, refuse and count its calls.
        (MADE / "xdo/hooks").mkdir(parents=True)
        subprocess.run(["cc", "-std=c99", "-O2", "-fPIC", "-Wall", "-Wextra", "-shared", "-Wl,-soname,libxdo.so.3",
                        "-Wl,-z,defs", "-Wl,-Bsymbolic-functions", SOURCE / "scripts/test-input-lifetime-provider.c",
                        "-lX11", "-lX11-xcb", "-lxcb", "-lXtst", "-ldl", "-pthread",
                        "-o", MADE / "xdo/hooks/libxdo.so.3"], check=True)
        (MADE / "xdo/complete").mkdir()
        subprocess.run(["python3", "-I", "-S", SOURCE / "libs/libxdo-sys-stub/native/build.py",
                        "--output", MADE / "xdo/complete/libxdo.so.3"], check=True)
    if set(groups) & set(X11_GROUPS):
        x11_programs().build(groups)
    # The guest itself, where `root` runs, has no libsodium.
    shutil.copy2("/usr/lib/x86_64-linux-gnu/libsodium.so.23", MADE / "libsodium.so.23", follow_symlinks=True)


def x11_programs():
    spec = importlib.util.spec_from_file_location("x11_native_tests", SOURCE / "scripts/x11_native_tests.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


# ---- run

@contextlib.contextmanager
def x_server(*screens, display=98, cookies=None, options=(), ends=False):
    """An X server without TCP; yields the environment for its clients. With `ends` a test may end it."""
    environment = dict(os.environ, DISPLAY=f":{display}", XDG_SESSION_TYPE="x11", RUSTDESK_NATIVE_TESTS="1",
                       XKB_CONFIG_ROOT="/usr/share/X11/xkb", LD_LIBRARY_PATH=f"{XVFB}/usr/lib/x86_64-linux-gnu")
    access = ["-ac"]
    if cookies:
        access, environment["XAUTHORITY"] = ["-auth", cookies], str(cookies)
    sizes = [word for number, size in enumerate(screens or ["640x480x24"]) for word in ("-screen", str(number), size)]
    socket = Path(f"/tmp/.X11-unix/X{display}")
    with open(f"/tmp/xvfb-{display}.log", "w+") as log:
        server = subprocess.Popen([XVFB / "usr/bin/Xvfb", f":{display}", *sizes, "-nolisten", "tcp", "-noreset", *access,
                                   *options], env=environment, stdout=log, stderr=log)
        try:
            for _ in range(200):
                if socket.is_socket() or server.poll() is not None:
                    break
                time.sleep(0.05)
            yield dict(environment, RUSTDESK_NATIVE_X_SERVER=str(server.pid))
            if server.poll() is not None and not ends:
                log.seek(0)
                failed.append("Xvfb")
                print("FAILED  the X server ended during the tests\n" + log.read()[-4000:])
        finally:
            server.terminate()
            server.wait(timeout=10)


LISTENER = "clipboard::clipboard_listener::native_tests::"


def x11():
    x11_cookies()
    with x_server(ends=True) as environment:
        tests("rustdesk", LISTENER + "the_end_of_the_server", environment=environment)
    with x_server() as environment:
        tests("rustdesk", *(LISTENER + name for name in (
            "a_display", "a_listener", "a_silent", "a_thread", "an_old", "the_age", "the_last", "the_listener")), environment=environment)
        tests("rustdesk", "server::clipboard_service::", environment=environment)
        tests("arboard", "tests::all_tests", environment=environment)
        tests("rustdesk", "clipboard::write_", "whiteboard::linux::", environment=environment)
        # Without the library XDO the state of the keyboard cannot be read, and held keys are released all the same.
        tests("rustdesk", "input_release_native_tests::physical_lease", environment=environment)
        tests("rustdesk", "whiteboard::server::", environment=dict(
            environment, RUSTDESK_WHITEBOARD_LAUNCH_PARENT=str(os.getpid()),
            RUSTDESK_WHITEBOARD_ENDPOINT="_whiteboard_" + bytes(range(16)).hex()))


def x11_cookies():
    """Which files of cookies the clipboard listener takes. The test names them by these variables."""
    def record(cookie, family=65535, address=b"", number=b"94", name=b"MIT-MAGIC-COOKIE-1"):
        fields = (address, number, name, cookie)
        return struct.pack(">H", family) + b"".join(struct.pack(">H", len(field)) + field for field in fields)

    folder = Path("/tmp/listener-cookies")
    folder.mkdir()
    right, wrong, host = bytes(range(16)), bytes(16), os.uname().nodename.encode()
    good, padding = record(right), struct.pack(">HHHHH", 253, 0, 0, 0, 0)
    padding *= (1024 * 1024 - len(good)) // len(padding)
    files = {
        "BAD": record(wrong), "EMPTY": b"", "LARGE": padding + good + bytes(11), "TRUNCATED": b"\0",
        "TRAILING": good + b"\0", "UNREADABLE": good, "FIRST": record(wrong) + good, "BOUNDARY": padding + good,
        "WILDCARD": record(right, 256, host, b""), "RIGHT": good,
        "LOCAL": record(right, 256, host, name=b"XDM-AUTHORIZATION-1") + record(right, 0, host)
                 + record(right, 256, b"not-this-host") + record(right, 256, host, b"95") + record(right, 256, host),
    }
    for name, content in files.items():
        (folder / name).write_bytes(content)
    (folder / "UNREADABLE").chmod(0)
    for name in ("FIFO", "WRITER"):
        os.mkfifo(folder / name)
    (folder / "FIFO_LINK").symlink_to("FIFO")
    (folder / "LINK").symlink_to("RIGHT")
    (folder / "DIRECTORY").mkdir()
    with x_server(display=94, cookies=folder / "RIGHT") as environment:
        tests("rustdesk", LISTENER + "only_the_right_cookie", environment=dict(environment, **{
            f"CLIPBOARD_TEST_{name}_AUTHORITY": str(folder / name)
            for name in (*files, "FIFO", "WRITER", "FIFO_LINK", "LINK", "DIRECTORY", "ABSENT")}))


def x11_with_hooks():
    with x_server() as environment:
        tests("rustdesk", "cursor_lifetime_native_tests::", "connection_workers_native_tests::", environment=environment)
        for fault in ("map", "key"):
            tests("rustdesk", "input_lifetime_native_tests::", environment=dict(environment, INPUT_LIFETIME_FAULT=fault))


def capture():
    for depth in (24, 16):
        with x_server(f"129x33x{depth}") as environment:
            paint(depth)
            tests("scrap", f"native_x11_capture_{depth}", environment=environment)


def paint(depth):
    """Four stripes on the root window: red, green, blue and white. The test in libs/scrap compares every pixel."""
    x11 = ctypes.CDLL("libX11.so.6")
    pointer, number, unsigned = ctypes.c_void_p, ctypes.c_int, ctypes.c_ulong
    for name, arguments, result in (
            ("XOpenDisplay", [ctypes.c_char_p], pointer), ("XDefaultRootWindow", [pointer], unsigned),
            ("XCreateGC", [pointer, unsigned, unsigned, pointer], pointer),
            ("XSetForeground", [pointer, pointer, unsigned], number),
            ("XFillRectangle", [pointer, unsigned, pointer, number, number, ctypes.c_uint, ctypes.c_uint], number),
            ("XCloseDisplay", [pointer], number)):
        function = getattr(x11, name)
        function.argtypes, function.restype = arguments, result
    display = x11.XOpenDisplay(b":98")
    root = x11.XDefaultRootWindow(display)
    context = x11.XCreateGC(display, root, 0, None)
    colours = (0xf800, 0x07e0, 0x001f, 0xffff) if depth == 16 else (0xff0000, 0x00ff00, 0x0000ff, 0xffffff)
    for index, colour in enumerate(colours):
        left, right = index * 129 // 4, (index + 1) * 129 // 4
        x11.XSetForeground(display, context, colour)
        x11.XFillRectangle(display, root, context, left, 0, right - left, 33)
    x11.XCloseDisplay(display)


def whiteboard():
    execute("the whiteboard program and its parent",
            ["python3", "-I", "-S", SOURCE / "scripts/run-whiteboard-helper-probe.py", MADE / "whiteboard"], seconds=240)


def sound():
    for signal, filters in (("sine", ["ipc::pulse_audio::tests::real_"]), ("silent", ["client::audio_playback_tests::"])):
        # The fixture is shared with other modes. It starts a sound server, runs this program below it, and joins it.
        execute(f"the sound server with {signal}", ["bash", "-euo", "pipefail", "-c", """
            source "$1/scripts/pa-runtime-fixture.sh"
            trap 'status=$?; pa_fixture_stop || status=1; rm -rf "$PA_FIXTURE_WORK"; exit $status' EXIT
            pa_fixture_prepare /inputs/pa-runtime.tar.gz
            export "${PA_FIXTURE_ENV[@]}"
            pa_fixture_start "$2"
            export RUSTDESK_PA_NATIVE_TEST=1 RUSTDESK_PA_NATIVE_PACTL=$PA_FIXTURE_PACTL
            export RUSTDESK_PA_NATIVE_SINE_MODULE=$PA_FIXTURE_SINE_MODULE
            python3 -I -S "$1/scripts/native-tests.py" tests rustdesk "${@:3}"
            """, "sound", SOURCE, signal, *filters], seconds=240)


def run(groups):
    if "accounts" in groups:
        tests("hbb_common", "config::option_tests::")
        tests("scrap", "native_recording_unix_permissions_bound_inherited_acl")
    for group, function in (("x11", x11), ("capture", capture), ("whiteboard", whiteboard), ("sound", sound)):
        if group in groups:
            function()
    for group in X11_GROUPS:
        if group in groups:
            getattr(x11_programs(), group)()


def library(state):
    """The library XDO is where the package has it, in one of its states."""
    if state == "hooks":
        x11_with_hooks()
        return
    if state == "complete" and (MADE / "xdo/hooks").exists():
        with x_server() as environment:
            tests("rustdesk", "input_release_native_tests::keyboard_disable",
                  "input_state_tests::native_x11_lock_keys", environment=environment)
    if (MADE / "loader_native").exists():
        x11_programs().library(state)


# ---- root, in the guest

def root(groups):
    os.umask(0o022)
    os.environ.update(LD_LIBRARY_PATH=str(MADE), HOME="/root", PATH="/usr/sbin:/usr/bin:/sbin:/bin")
    if "accounts" in groups:
        work = Path("/tmp/receive-authority")
        work.mkdir(mode=0o711)
        execute("files between root and another account", [MADE / "receive_authority", "run", work])
        tests("trusted_executable", "")
        service_config_root()
    if "logind" in groups:
        execute("sessions of the real logind", ["python3", "-I", "-S",
                SOURCE / "scripts/test-linux-logind-session-selection.py", MADE / "hbb_common"], seconds=240)


def service_config_root():
    """Where the service of an account keeps its settings, as the real passwd file says it."""
    homes = Path("/var/lib/config-root-test")
    accounts = {"root": (0, homes / "root"), "user-service": (3001, homes / "user"), "user-owned": (3001, homes / "user"),
                "missing-home": (3002, homes / "absent"), "relative-home": (3003, "relative-home"),
                "missing-account": (3999, None)}
    for home in (homes, homes / "root", homes / "user"):
        home.mkdir()
    with open("/etc/passwd", "a") as passwd:
        for name, (uid, home) in accounts.items():
            if uid and home and name != "user-owned":
                passwd.write(f"config-{uid}:x:{uid}:{uid}::{home}:/bin/false\n")
    for name, (uid, home) in accounts.items():
        home = "/root" if name == "root" else home
        execute(f"the settings of a service: {name}", [
            "setpriv", f"--reuid={uid}", f"--regid={uid}", "--clear-groups", "--no-new-privs", "--bounding-set=-all",
            "--inh-caps=-all", "--ambient-caps=-all", MADE / "hbb_common",
            "config::tests::linux_service_owned_config_root_native_passwd", "--exact", "--ignored"],
            dict(os.environ, HOME="/ambient-home", XDG_CONFIG_HOME="/ambient-xdg",
                 RUSTDESK_NATIVE_SERVICE_CONFIG_CASE=name, RUSTDESK_NATIVE_SERVICE_CONFIG_HOME=str(home)))


def main():
    step, arguments = sys.argv[1], sys.argv[2:]
    if step == "tests":
        tests(arguments[0], *arguments[1:])
    elif step == "library":
        library(*arguments)
    else:
        {"build": build, "run": run, "root": root}[step](arguments or GROUPS)
    if failed:
        sys.exit(f"native-tests: {len(failed)} failed: " + ", ".join(failed))


if __name__ == "__main__":
    main()
