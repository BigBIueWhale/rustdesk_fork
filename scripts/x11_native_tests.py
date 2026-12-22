"""The X11 code of the product against real X servers, for scripts/native-tests.py.

The programs compile files of the product together with a test that replaces single calls of a library (`--wrap`), so
that a reply can be missing, malformed or late. The groups are
    keys      keys and text through our library XDO, Enigo and the lock keys around a key press
    contexts  one connection to the server for each thread, and the cursor
    focus     which window has the focus, also when the server stalls, dies or refuses the cookie
    screen    the monitors and the shared-memory capture
    cursor    the cursors that the Flutter plugin makes
"""

import contextlib
import os
from pathlib import Path
import re
import selectors
import shutil
import signal
import socket
import struct
import subprocess
import threading
import time
from __main__ import MADE, SOURCE, cargo, execute, failed, x_server

OUT = Path("/cargo-target/x11")  # Where the Rust programs include the parts that `cut` writes.
NATIVE = SOURCE / "libs/libxdo-sys-stub/native"
TWO_SCREENS = ("640x480x24", "800x600x24")
ASAN = {"ASAN_OPTIONS": "detect_leaks=0:abort_on_error=0:disable_coredump=1"}


# ---- build

def cut(name, file, first, last, *edit):
    """Write the part of a source file from `first` up to `last`, for a program that includes it."""
    text = (SOURCE / file).read_text()
    if text.count(first) != 1 or last not in text.split(first)[1]:
        raise SystemExit(f"{file} no longer has one part from {first!r} to {last!r}")
    part = first + text.split(first)[1].split(last)[0]
    (OUT / name).write_text(part.replace(*edit) if edit else part)


def compile_c(name, *arguments, wrap=(), compiler="cc"):
    subprocess.run([compiler, "-Wall", "-Wextra", *map(str, arguments), *(f"-Wl,--wrap={symbol}" for symbol in wrap),
                    "-o", MADE / name], cwd=SOURCE / "scripts", check=True)


def compile_rust(name, source, *arguments, wrap=(), edition="2021"):
    subprocess.run(["rustc", f"--edition={edition}", source, "-o", MADE / name, *map(str, arguments),
                    *(word for symbol in wrap for word in ("-C", f"link-arg=-Wl,--wrap={symbol}"))],
                   cwd=SOURCE / "scripts", check=True)


def crates(*names):
    """Compile crates of Cargo.lock and return the arguments that link them."""
    messages = cargo("build", *(word for name in names for word in ("--package", name)))
    libraries = {message["target"]["name"]: message["filenames"][0] for message in messages
                 if message["target"]["name"] in names and message["filenames"][0].endswith(".rlib")}
    return {name: ("--extern", f"{name}={libraries[name]}", "-L", "dependency=/cargo-target/debug/deps") for name in names}


def build(groups):
    OUT.mkdir()
    extern = crates("log", "libc", "rdev")
    complete = MADE / "xdo/complete"
    if {"keys", "contexts"} & set(groups):
        build_libraries()
        (OUT / "libxdo.so").symlink_to(complete / "libxdo.so.3")
    xdo = ("-L", f"native={OUT}", "-C", f"link-arg=-Wl,-rpath,{complete}")
    if "keys" in groups:
        build_keys(extern, xdo, complete)
    if "contexts" in groups:
        cut("x11-cursor-position.rs", "src/platform/linux.rs", "pub fn get_cursor_pos()",
            "/// Clip cursor - Linux implementation is a no-op.")
        cut("x11-cursor-reset.rs", "src/platform/linux.rs", "pub fn reset_input_cache()", "pub fn get_focused_display(")
        cut("x11-cursor-bounds.rs", "src/platform/mod.rs", "pub(crate) const MAX_CURSOR_RGBA_BYTES:",
            "#[cfg(all(test, not(any(target_os")
        compile_rust("contexts", "test-x11-thread-context.rs", *extern["log"], *xdo,
                     wrap=("XCloseDisplay", "XOpenDisplay", "xdo_free", "xdo_new", "XFixesGetCursorImage", "XFree"))
    if "focus" in groups:
        for name, source in (("focus", "test-x11-window-focus.rs"), ("focus-lifecycle", "test-x11-focus-lifecycle.rs")):
            compile_c(f"{name}.o", "-std=c11", "-Werror", "-c", "test-x11-window-focus.c")
            compile_rust(name, source, *extern["libc"], "-C", f"link-arg={MADE / name}.o", "-C", "link-arg=-lX11",
                         wrap=("xcb_intern_atom", "xcb_get_geometry", "xcb_wait_for_reply", "xcb_get_setup", "free"))
    if "screen" in groups:
        for folder, files in (("x11", ("display", "ffi", "iter", "server", "capturer")), ("common", ("x11", "frame_compare"))):
            (OUT / folder).mkdir()
            for name in files:
                shutil.copyfile(SOURCE / f"libs/scrap/src/{folder}/{name}.rs", OUT / folder / f"{name}.rs")
        shutil.copyfile(SOURCE / "scripts/test-x11-display.rs", OUT / "screen.rs")
        compile_rust("screen", OUT / "screen.rs", edition="2018", wrap=(
            "xcb_randr_get_monitors", "xcb_randr_get_monitors_unchecked", "xcb_randr_get_monitors_reply",
            "xcb_randr_get_monitors_monitors_iterator", "xcb_randr_monitor_info_next", "xcb_get_setup",
            "xcb_get_atom_name", "xcb_get_atom_name_reply", "xcb_get_atom_name_name", "xcb_get_geometry_reply",
            "xcb_shm_get_image", "xcb_shm_get_image_reply", "xcb_shm_attach_checked", "xcb_shm_detach_checked",
            "xcb_request_check", "xcb_shm_query_version", "xcb_shm_query_version_reply"))
        compile_c("monitors", "-std=c11", "-Werror", "test-x11-monitor-topology.c", "-lX11", "-lXrandr", "-lXtst")
    if "cursor" in groups:
        plugin = "flutter/third_party/flutter_custom_cursor/linux/flutter_custom_cursor_plugin.cc"
        cut("create.inc", plugin, "static string create_custom_cursor(", "\nstatic bool set_custom_cursor(")
        cut("delete.inc", plugin, "static bool delete_custom_cursor(", "\n// Called when a method call")
        gtk = subprocess.check_output(["pkg-config", "--cflags", "--libs", "gtk+-3.0", "xfixes", "x11"], text=True)
        (OUT / "cursor-plugin-functions.inc").write_text('#include "create.inc"\n#include "delete.inc"\n')
        compile_c("cursors", "-std=c++14", f"-I{OUT}", "test-linux-cursor-image.cc", *gtk.split(), compiler="g++")


def build_libraries():
    """Our library XDO as the package has it, and in the states in which the loader must refuse it."""
    changes = {
        "complete": None, "no-xtest": None, "writable": None,
        "missing-mouse-up": ("xdo.c", "", "#define xdo_mouse_up renamed_mouse_up\n", ""),
        "missing-key-input": ("xdo.c", "", "#define xdo_enter_text_scalar renamed_key_input\n", ""),
        "wrong-version": ("xdo_version.h", "-rustdesk24", "-rustdesk23", ""),
        # The server's answers about modifier keys and lights fail, so text cannot be entered.
        "reject-text": ("xdo.c", "", "#define XGetModifierMapping no_modifier_mapping\n"
                        "#define XkbGetNamedIndicator no_named_indicator\n", """
XModifierKeymap *no_modifier_mapping(Display *display) { (void)display; return NULL; }
Bool no_named_indicator(Display *d, Atom a, int *i, Bool *s, XkbIndicatorMapPtr m, Bool *r) {
  (void)d; (void)a; (void)i; (void)s; (void)m; (void)r; return False;
}
"""),
    }
    for state, change in changes.items():
        folder = MADE / "xdo" / state
        if (folder / "libxdo.so.3").exists():
            continue
        folder.mkdir(parents=True, exist_ok=True)
        source = NATIVE
        if change:
            source = OUT / f"xdo-{state}"
            shutil.copytree(NATIVE, source)
            file, old, new, end = change
            text = (source / file).read_text()
            if old and text.count(old) != 1:
                raise SystemExit(f"{file} no longer has one {old}")
            (source / file).write_text((text.replace(old, new) if old else new + text) + end)
        subprocess.run(["python3", "-I", "-S", source / "build.py", "--output", folder / "libxdo.so.3"], check=True)
    (MADE / "xdo/writable/libxdo.so.3").chmod(0o664)
    (MADE / "xdo/absent").mkdir()
    for package, example in (("libxdo-sys", "loader_native"), ("enigo", "xdo_native")):
        cargo("build", "--package", package, "--example", example)
        shutil.copy2(f"/cargo-target/debug/examples/{example}", MADE / example)


def build_keys(extern, xdo, complete):
    sanitizer = ("-std=c99", "-O1", "-g", "-fsanitize=address", "-fno-omit-frame-pointer")
    libraries = (NATIVE / "xdo.c", "-lX11", "-lXtst", "-lX11-xcb", "-lxcb")
    compile_c("constructor", *sanitizer, "test-xdo-constructor.c", *libraries, wrap=(
        "calloc", "free", "XOpenDisplay", "XCloseDisplay", "XTestQueryExtension", "XkbGetMap", "XkbFreeKeyboard",
        "XGetKeyboardMapping", "XkbKeycodeToKeysym", "XGetModifierMapping"))
    compile_c("input-state", *sanitizer, "test-xdo-input-state.c", *libraries, wrap=(
        "free", "XGetXCBConnection", "xcb_connection_has_error", "xcb_query_pointer_reply", "xcb_query_keymap_reply",
        "XInternAtom", "XkbGetNamedIndicator", "XTestFakeKeyEvent", "XTestFakeButtonEvent", "XChangeKeyboardMapping",
        "XkbLockGroup"))
    compile_c("scratch-key", *sanitizer, "test-xdo-scratch-key.c", *libraries, wrap=(
        "XkbGetMap", "XkbFreeKeyboard", "XkbChangeMap", "XkbGetState", "XkbLockGroup", "XTestFakeKeyEvent",
        "XChangeKeyboardMapping", "XGetModifierMapping", "XFreeModifiermap", "XGetXCBConnection",
        "xcb_connection_has_error", "xcb_query_keymap_reply", "free", "malloc", "calloc", "realloc", "strdup"))
    compile_c("mouse-modifiers", "-std=c11", "-Werror", "test-xdo-mouse-modifiers.c", "-L", OUT,
              f"-Wl,-rpath,{complete}", "-lxdo", "-lX11", "-lXtst")
    compile_c("text-observer", "-std=c11", "-Werror", "test-x11-text-observer.c", "-lX11")
    compile_c("keymap-lifetime.so", "-std=c11", "-Werror", "-shared", "-fPIC", "test-xdo-keymap-lifetime.c", "-ldl")
    compile_c("enigo-cleanup.o", "-std=c11", "-Werror", "-c", "test-x11-enigo-cleanup.c")
    cut("enigo-api.rs", "libs/enigo/src/lib.rs", "///\npub type ResultType =",
        '#[cfg(any(target_os = "android", target_os = "ios"))]\nstruct Enigo;', "mod keyboard_state;",
        f'#[path = "{SOURCE}/libs/enigo/src/keyboard_state.rs"] mod keyboard_state;')
    cut("xdo-input-state.rs", "libs/libxdo-sys-stub/src/lib.rs",
        "#[repr(C)]\n#[derive(Default)]\npub struct XdoInputState {", "\n}\n")
    with open(OUT / "xdo-input-state.rs", "a") as state:
        state.write("\n}\n")
    cut("lock-modes-handler.rs", "src/server/input_service.rs",
        '#[cfg(any(target_os = "windows", target_os = "linux"))]\nstruct LockModesHandler {',
        '#[inline]\n#[cfg(target_os = "windows")]\nfn should_disable_numlock(')
    compile_rust("enigo", "test-x11-enigo-route.rs", *extern["log"], *extern["rdev"], *xdo,
                 "-C", f"link-arg={MADE / 'enigo-cleanup.o'}", "-C", "link-arg=-lXtst", "-C", "link-arg=-ldl",
                 "-C", "link-arg=-Wl,--export-dynamic-symbol=XkbChangeMap",
                 "-C", "link-arg=-Wl,--export-dynamic-symbol=XTestFakeKeyEvent",
                 wrap=("xdo_new_with_opened_display", "xdo_free", "XOpenDisplay", "XCloseDisplay"))


# ---- run

def check(program, *arguments, environment, seconds=30, **expected):
    execute(" ".join((program, *arguments)), [MADE / program, *arguments], environment, seconds, **expected)


@contextlib.contextmanager
def no_tcp(display):
    """A display that is not there must be refused, and not looked for through TCP. Only this container sees the port."""
    with socket.create_server(("127.0.0.1", 6000 + display)) as listener:
        yield
        listener.settimeout(0.1)
        try:
            listener.accept()[0].close()
        except TimeoutError:
            return
        failed.append(f"TCP to display {display}")
        print(f"FAILED  a program looked for display {display} through TCP")


def lines(process, *expected, seconds=15):
    """Wait until a running program has printed these lines, one after the other."""
    deadline = time.monotonic() + seconds
    with selectors.DefaultSelector() as streams:
        streams.register(process.stdout, selectors.EVENT_READ)
        for line in expected:
            read = b""
            while not f"\n{read.decode(errors='replace')}".endswith(f"\n{line}\n"):
                byte = streams.select(max(0, deadline - time.monotonic())) and os.read(process.stdout.fileno(), 1)
                if not byte:
                    raise RuntimeError(f"it did not print {line!r}, only {read!r}")
                read += byte


@contextlib.contextmanager
def talking(name, *command, environment):
    """A program that is told step by step what to do. What fails inside is its failure."""
    process = subprocess.Popen([MADE / command[0], *command[1:]], env=environment, stdin=subprocess.PIPE,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, bufsize=0)
    try:
        yield process
        process.stdin.close()
        rest = process.stdout.read()
        if process.wait(timeout=15):
            raise RuntimeError(f"status {process.returncode}: {rest.decode(errors='replace')}")
        print(f"ok      {name}", flush=True)
    except (OSError, RuntimeError, subprocess.TimeoutExpired) as error:
        process.kill()
        failed.append(name)
        print(f"FAILED  {name}: {error}\n{process.stdout.read().decode(errors='replace')[-4000:]}", flush=True)
    finally:
        process.kill()
        process.wait()


def keys():
    with x_server(*TWO_SCREENS) as environment:
        for program in ("constructor", "input-state"):
            check(program, environment=dict(environment, **ASAN))
        for scenario in ((), ("lock-modes",), ("cleanup-refusal",), ("cleanup-input-admission",), ("cleanup-retry",)):
            check("enigo", *scenario, environment=environment)
        for scenario in ("route", "diagnostic"):
            with no_tcp(95):
                check("enigo", scenario, environment=environment)
        plain = {name: value for name, value in environment.items() if name != "LANG" and not name.startswith("LC_")}
        for locale in ({}, {"LC_ALL": "C"}, {"LC_ALL": "not-installed"}):
            with talking(f"text with the locale {locale}", "text-observer", environment=plain | locale) as observer:
                lines(observer, "X11_TEXT_OBSERVER=ready")
                check("enigo", "text", environment=plain | locale)
        for scenario in ("layout", "layout-repeat"):
            with talking(f"{scenario}, as it is seen", "text-observer", scenario, environment=environment) as observer:
                lines(observer, "X11_TEXT_OBSERVER=ready")
                with talking(scenario, "enigo", scenario,
                             environment=dict(environment, LD_PRELOAD=str(MADE / "keymap-lifetime.so"))) as injector:
                    lines(injector, "X11_ENIGO_LAYOUT_CHILD=ready")
                    observer.stdin.write(b"M")
                    lines(observer, "X11_TEXT_LAYOUT=changed-after-construction")
                    injector.stdin.write(b"D")
                    injector.stdin.close()
                    heap = injector.stdout.read().decode()
                    if not re.search(r"KEYMAP_HEAP allocations=[1-9]\d* retirements=[1-9]\d* live=0$", heap, re.M):
                        raise RuntimeError(f"a keyboard map was not freed: {heap}")
    with x_server() as environment:
        check("scratch-key", environment=dict(environment, **ASAN))
    with x_server() as environment:
        check("mouse-modifiers", environment=environment)
    # A key that cannot be released must not be forgotten: the program aborts.
    for fault in ("map", "key"):
        for way in ("drop", "unwind"):
            with x_server(display=97) as environment:
                check("enigo", f"cleanup-abort-{fault}-{way}", environment=environment, status=-signal.SIGABRT)


def library(state):
    """`state` is what is mounted where the package has our library XDO."""
    options = ("-extension", "XTEST") if state == "no-xtest" else ()
    with x_server(options=options) as environment:
        if state != "reject-text":
            check("loader_native", state, environment=environment)
        check("xdo_native", state, environment=environment)


def cookie(value, name=b"MIT-MAGIC-COOKIE-1", number=b"", family=256, address=None):
    """A record of an Xauthority file. 256 is the family of this machine."""
    fields = (socket.gethostname().encode() if address is None else address, number, name, value)
    return struct.pack(">H", family) + b"".join(struct.pack(">H", len(field)) + field for field in fields)


@contextlib.contextmanager
def cookie_server(display, name=b"MIT-MAGIC-COOKIE-1"):
    """An X server that asks for a cookie; yields its clients' environment and the folder with valid, wrong and no one."""
    folder = Path(f"/tmp/cookies-{display}")
    folder.mkdir()
    valid = bytearray(range(16))
    if name == b"XDM-AUTHORIZATION-1":
        valid[8] = 0  # The first byte of its key, which the server wants to be zero.
    number = str(display).encode()
    (folder / "valid").write_bytes(cookie(bytes(valid), name, number))
    (folder / "wrong").write_bytes(cookie(bytes(reversed(valid)), name, number))
    try:
        with x_server(display=display, cookies=folder / "valid") as environment:
            yield environment, folder
    finally:
        shutil.rmtree(folder)


def contexts():
    with x_server(*TWO_SCREENS) as environment:
        for scenario in ((), ("cursor-position",), ("cursor-snapshots",), ("concurrent-contexts",), ("focus-root",),
                         ("concurrent-contexts",), ("focus-pointer",)):
            check("contexts", *scenario, environment=environment)
        for scenario in ("route-xlib", "route-xdo"):
            with no_tcp(95):
                check("contexts", scenario, environment=environment)
    for scenario in ("retry-xlib", "retry-xdo"):
        name = f"contexts {scenario}: the server starts later"
        with talking(name, "contexts", scenario, environment=environment) as process:
            lines(process, "ready")
            with x_server(display=97):
                process.stdin.write(b"S")
                process.wait(timeout=10)
    with cookie_server(93) as (environment, folder):
        for credential in ("valid", "wrong", "missing", "valid"):
            check("contexts", f"auth-{credential}", environment=dict(environment, XAUTHORITY=str(folder / credential)))


def focus():
    with x_server(*TWO_SCREENS) as environment:
        check("focus", environment=environment)
        with no_tcp(97):
            check("focus-lifecycle", "route", environment=environment)
    for scenario in ("stalled", "dead", "fragmented", "backpressure", "constructor") * 3:
        focus_lifecycle(scenario)
    for name in (b"MIT-MAGIC-COOKIE-1", b"XDM-AUTHORIZATION-1"):
        with cookie_server(92, name) as (environment, folder):
            for credential in ("valid", "wrong", "missing", "valid"):
                check("focus-lifecycle", f"auth-{credential}",
                      environment=dict(environment, XAUTHORITY=str(folder / credential)))
            focus_cookies(name, environment, folder)


def focus_lifecycle(scenario):
    """The server stops, dies, sends half a reply or takes no more requests, and is well again afterwards."""
    token = {"stalled": b"T", "dead": b"D", "fragmented": b"F", "backpressure": b"B", "constructor": b"C"}[scenario]
    with contextlib.ExitStack() as owned:
        first = owned.enter_context(contextlib.ExitStack())
        environment = first.enter_context(x_server())
        server = int(environment["RUSTDESK_NATIVE_X_SERVER"])
        relay = owned.enter_context(contextlib.closing(HalfReply())) if scenario == "fragmented" else None
        with talking(f"focus {scenario}", "focus-lifecycle", scenario, environment=environment) as process:
            lines(process, "ready")
            if scenario == "dead":
                first.close()
            elif relay:
                relay.armed.set()
            else:
                os.kill(server, signal.SIGSTOP)
                owned.callback(os.kill, server, signal.SIGCONT)
                while ") T " not in Path(f"/proc/{server}/stat").read_text():
                    time.sleep(0.005)
            process.stdin.write(token)
            lines(process, "waiting", "given up")
            if scenario == "dead":
                owned.enter_context(x_server())
            elif relay:
                relay.close()
                owned.enter_context(contextlib.closing(HalfReply()))
            else:
                os.kill(server, signal.SIGCONT)
            process.stdin.write(b"R")
            process.wait(timeout=10)


class HalfReply:
    """Between display 99 and the server of display 98. Once armed, it holds back the end of the next property reply."""

    def __init__(self):
        self.path = Path("/tmp/.X11-unix/X99")
        self.armed, self.stopped = threading.Event(), threading.Event()
        self.listener = socket.socket(socket.AF_UNIX)
        self.listener.bind(str(self.path))
        self.listener.listen(1)
        self.worker = threading.Thread(target=self.run)
        self.worker.start()

    def run(self):
        self.listener.settimeout(0.05)
        while not self.stopped.is_set():
            with contextlib.suppress(TimeoutError):
                client = self.listener.accept()[0]
                break
        else:
            return
        with client, socket.socket(socket.AF_UNIX) as server:
            server.connect("/tmp/.X11-unix/X98")
            setup, packets, holding = True, b"", False
            with selectors.DefaultSelector() as streams:
                streams.register(client, selectors.EVENT_READ)
                streams.register(server, selectors.EVENT_READ)
                while not self.stopped.is_set():
                    for key, _ in streams.select(0.05):
                        try:
                            data = key.fileobj.recv(32768)
                        except ConnectionError:
                            data = b""
                        if not data:
                            return
                        if key.fileobj is client:
                            server.sendall(data)
                            continue
                        packets += data
                        while not holding and len(packets) >= (8 if setup else 32):
                            size = (8 + int.from_bytes(packets[6:8], "little") * 4 if setup else
                                    32 + (int.from_bytes(packets[4:8], "little") * 4 if packets[0] in (1, 35) else 0))
                            if len(packets) < size:
                                break
                            holding = self.armed.is_set() and not setup and size > 32
                            client.sendall(packets[:32 if holding else size])
                            packets, setup = packets[size:], False

    def close(self):
        self.stopped.set()
        self.worker.join()
        self.listener.close()
        self.path.unlink(missing_ok=True)


def focus_cookies(name, environment, folder):
    """Files that are no list of cookies, and which record of a good list counts."""
    files = folder / "files"
    files.mkdir()
    record = (folder / "valid").read_bytes()
    value, wrong = record[-16:], bytes(16)
    os.mkfifo(files / "fifo")
    (files / "directory").mkdir()
    refused = {"oversized": bytes(1024 * 1024 + 1), "half a family": b"\1", "half a field": b"\1\0\xff\xff",
               "more behind it": record + b"\0", "without a cookie": record[:-18] + b"\0\0", "unreadable": record}
    with contextlib.closing(socket.socket(socket.AF_UNIX)) as endpoint:
        endpoint.bind(str(files / "socket"))
        for case, data in refused.items():
            (files / case).write_bytes(data)
        (files / "unreadable").chmod(0)
        for path in (files / "fifo", files / "directory", files / "socket", Path("/dev/zero"), *(files / case for case in refused)):
            # It gives the file up at once, and takes the good one afterwards.
            check("focus-lifecycle", "auth-file-refuse", str(folder / "valid"),
                  environment=dict(environment, XAUTHORITY=str(path)))
    padding = cookie(bytes(65535), b"", b"", 0, b"")
    empty = len(cookie(b"", b"", b"", 0, b""))
    count, rest = divmod(1024 * 1024 - len(record) - empty, len(padding))
    xdm = name == b"XDM-AUTHORIZATION-1"
    key = bytes([*range(8), 0, *range(9, 16)])
    accepted = {
        "any family": cookie(value, name, b"92", 65535, b"other"), "any display": cookie(value, name),
        "others before it": (cookie(wrong, name, b"92", 0) + cookie(wrong, name, b"92", address=b"other")
                             + cookie(wrong, name, b"93") + cookie(wrong, b"unknown", b"92") + record),
        "as large as allowed": record + padding * count + cookie(bytes(rest), b"", b"", 0, b""),
        "name-\udcff": record,
    }
    if xdm:
        accepted["the better protocol"] = cookie(bytes(range(16)), b"MIT-MAGIC-COOKIE-1", b"92") + cookie(key, name, b"92")
    for case, data in accepted.items():
        (files / case).write_bytes(data)
        check("focus-lifecycle", "auth-valid", environment=dict(environment, XAUTHORITY=str(files / case)))
    (files / "link").symlink_to(folder / "valid")
    check("focus-lifecycle", "auth-valid", environment=dict(environment, XAUTHORITY=str(files / "link")))
    (files / "first counts").write_bytes(cookie(wrong, name, b"92") + record)
    check("focus-lifecycle", "auth-wrong", environment=dict(environment, XAUTHORITY=str(files / "first counts")))
    (files / ".Xauthority").write_bytes(record)
    check("focus-lifecycle", "auth-valid", environment=dict(environment, HOME=str(files)))
    check("focus-lifecycle", "auth-wrong", environment=dict(environment, HOME=str(files), XAUTHORITY=""))


def screen():
    with x_server(*TWO_SCREENS) as environment:
        with no_tcp(96):
            check("screen", "server-route", environment=environment)
        for scenario in ("server-selectors", "shm-status", "enumerate", "reject", "atom-reject", "atom-name", "setup-short",
                         "setup-vendor", "setup-formats", "setup-roots", "setup-depths", "setup-visuals", "setup-trailing",
                         "bounds-atom-length", "bounds-atom-padding", "bounds-mon-count", "bounds-mon-length",
                         "bounds-mon-total", "bounds-mon-span", "bounds-mon-sum", "bounds-valid", "capture-24",
                         "capture-mapping", "capture-reject", "capture-attach-reject", "capture-construction-failure",
                         "capture-reply-layout", "capture-missing-reply"):
            check("screen", scenario, environment=environment)
    with x_server(*TWO_SCREENS, ends=True) as environment:
        check("screen", "capture-connection-loss", environment=environment)
    with x_server("641x479x16") as environment:
        check("screen", "capture-16", environment=environment)
    with x_server("1280x480x24") as environment:
        check("monitors", "prepare", environment=environment)
        check("screen", "monitor-topology", environment=environment)
        check("monitors", "retire", environment=environment)
    with cookie_server(93) as (environment, folder):
        check("screen", "capture-auth", environment=environment)


def cursor():
    with x_server() as environment:
        check("cursors", environment=dict(environment, GDK_BACKEND="x11", G_DEBUG="fatal-warnings"))
