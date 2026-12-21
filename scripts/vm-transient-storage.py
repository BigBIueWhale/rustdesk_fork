#!/usr/bin/env python3
"""Ordinary-user SSD workspace admission and monitoring for owned QEMU runs."""
import argparse
import errno
import fcntl
import json
import os
from pathlib import Path
import select
import signal
import resource
import socket
import stat
import subprocess
import tempfile
import time

GIB = 1024 ** 3
SCRATCH_LIMIT = 16 * GIB
# RAM left for the other workloads on this machine, and for QEMU and its helpers.
HEADROOM = 6 * GIB
OVERHEAD = GIB
# Disk space left for the other projects on the shared SSD.
STORAGE_HEADROOM = 64 * GIB

# The only definition of where VM storage lives; the shell reads it through `locate`.
STORAGE_MOUNT = Path('/media/user/EDK8')
STORAGE_PROJECT = STORAGE_MOUNT / 'rustdesk_fork'
WORKSPACE_ROOT = STORAGE_PROJECT / 'vm/workspaces'
RUN_ROOT = STORAGE_PROJECT / 'vm/runs'
HEAVY_SLOT = STORAGE_PROJECT / 'locks/heavy.lock'


def storage_limits(profile, memory_mib):
    if profile == 'android-app':
        require(memory_mib == 20480, 'Android app build requires its 20 GiB guest')
        # Build/verification/emulator stages are sequential, each capped at 12 GiB.
        return 16 * GIB, 8 * GIB
    if profile == 'android-replay':
        require(memory_mib == 18432, 'Android replay requires its 18 GiB guest')
        # Concurrent runtime/observer caps total 15 GiB; retain 3 GiB for the guest.
        return 16 * GIB, 8 * GIB
    if profile == 'media-nokhwa':
        require(memory_mib == 4096, 'native camera supplier requires its 4 GiB guest')
        # Sealed vendor/image media and the single compiler/kernel overlay share scratch.
        return 12 * GIB, 8 * GIB
    if profile in ('media-kernel-tests', 'protobuf-parser'):
        require(memory_mib == 2048, f'{profile} requires its 2 GiB guest')
        return 4 * GIB, 3 * GIB
    if profile in ('ledger-token-count', 'authority-smoke', 'fixed-archive-tests'):
        require(memory_mib == 2048, f'{profile} storage profile requires its 2 GiB guest')
        # These guests build no product artifacts; preparation may provision the boot cache.
        return 4 * GIB, GIB
    if profile == 'hbb-common-fs':
        require(memory_mib == 6144, 'filesystem storage profile requires its 6 GiB guest')
        return 6 * GIB, 4 * GIB
    if profile == 'tcp-key-transition':
        require(memory_mib == 4096, 'TCP key-transition profile requires its 4 GiB guest')
        return 6 * GIB, 4 * GIB
    if profile == 'linux-logind':
        require(memory_mib == 8192, 'logind storage profile requires its 8 GiB guest')
        return 7 * GIB, 6 * GIB
    if profile == 'cpace-recovery-tests':
        require(memory_mib == 8192, 'CPace storage profile requires its 8 GiB guest')
        return 6 * GIB, 4 * GIB
    if profile == 'installer-package':
        require(memory_mib == 4096, 'installer package tests require their 4 GiB guest')
        return 6 * GIB, 4 * GIB
    if profile in ('flutter-locales', 'flutter-divider'):
        require(memory_mib == 2048, 'Flutter component tests require their 2 GiB guest')
        # Flutter-only component: no Rust/LLVM extraction or bridge generation.
        return 6 * GIB, 5 * GIB
    if profile == 'flutter-password-fields':
        require(memory_mib == 2048, 'password component tests require their 2 GiB guest')
        # Sequential Flutter-only suites; no native bridge or compiler inputs.
        return 5 * GIB, 4 * GIB
    if profile == 'flutter-file-columns':
        require(memory_mib == 2560, 'file-column tests require their 2.5 GiB guest')
        # Generate the bridge with selected toolchain components; no Rust compilation.
        return 6 * GIB, 5 * GIB
    if profile in ('flutter-file-progress', 'flutter-peer-search', 'flutter-audio-input'):
        require(memory_mib == 2560, 'native-widget tests require their 2.5 GiB guest')
        # Native Flutter artifacts, selected Rust components, and sequential Dart suites.
        return 19 * GIB // 4, 9 * GIB // 2
    if profile == 'flutter-credential-dialog':
        require(memory_mib == 4096, 'dialog storage profile requires its 4 GiB guest')
        return 7 * GIB, 6 * GIB
    if profile == 'flutter-dialog-tests':
        require(memory_mib == 3072, 'dialog tests require their 3 GiB guest')
        return 7 * GIB, 6 * GIB
    if profile == 'flutter-keyboard-layout':
        require(memory_mib == 3072, 'keyboard chooser requires its 3 GiB guest')
        return 7 * GIB, 6 * GIB
    if profile == 'linux-service-build':
        require(memory_mib == 8192, 'service build storage profile requires its 8 GiB guest')
        # Prepared media share one GiB beside the bounded build overlay.
        return 7 * GIB, 6 * GIB
    if profile == 'linux-service-receiver':
        require(memory_mib == 4096, 'service receiver requires its 4 GiB guest')
        return 6 * GIB, 5 * GIB
    if profile == 'x11-focus':
        require(memory_mib == 4096, 'focus storage profile requires its 4 GiB guest')
        # The unchanged 8 GiB QEMU ceiling leaves at most 1 GiB for prepared media.
        return 9 * GIB, 8 * GIB
    if profile == 'x11-key-input':
        require(memory_mib == 4096, 'input storage profile requires its 4 GiB guest')
        # Admission leaves the full existing QEMU ceiling free after preparation.
        return 9 * GIB, 8 * GIB
    if profile == 'linux-parent-libtest':
        require(memory_mib == 6144, 'parent library storage profile requires its 6 GiB guest')
        return 7 * GIB, 6 * GIB
    if profile == 'linux-flutter-build':
        require(memory_mib == 14336, 'Flutter app build requires its 14 GiB guest')
        # The two-job compiler is capped at 10 GiB; retain 4 GiB for the guest.
        return 16 * GIB, 12 * GIB
    if profile in ('linux-flutter-engine-prepare', 'linux-flutter-engine-build'):
        expected_memory = 4096 if profile == 'linux-flutter-engine-prepare' else 16384
        require(memory_mib == expected_memory, 'Flutter engine guest memory differs')
        # Authenticated sources alone occupy 8.64 GiB before image/build data.
        # Keep two GiB beside the overlay for the bounded input and seed media.
        return 16 * GIB, 14 * GIB
    if profile in ('linux-flutter-replay', 'android-storage-key'):
        require(memory_mib == 10240, f'{profile} requires its 10 GiB guest')
        return 7 * GIB, 6 * GIB
    if profile == 'linux-flutter-suspend':
        require(memory_mib == 10240, 'viewer suspension requires its 10 GiB guest')
        # Retained-app, single-lifecycle replay: one GiB beside the bounded overlay.
        return 6 * GIB, 5 * GIB
    if profile in ('main-config-key', 'language-selection', 'windows-pointer', 'linux-resource-limits', 'linux-resolution-lifetime', 'fusermount-process', 'linux-service-uid-tests',
                   'audio-buffer', 'audio-mailbox', 'file-block', 'control-egress', 'clipboard-response',
                   'debian-package-tests'):
        require(memory_mib == 2048, f'{profile} storage profile requires its 2 GiB guest')
        return 6 * GIB, 4 * GIB
    if profile in ('xrandr-acquisition', 'pake-timing', 'pake-allocation'):
        require(memory_mib == 4096, f'{profile} requires its 4 GiB guest')
        return 6 * GIB, 4 * GIB
    require(profile == 'standard', 'unknown VM storage profile')
    return SCRATCH_LIMIT, 8 * GIB


def require(condition, message):
    if not condition:
        raise ValueError(message)


def available_memory():
    for line in Path('/proc/meminfo').read_text().splitlines():
        if line.startswith('MemAvailable:'):
            return int(line.split()[1]) * 1024
    raise ValueError('MemAvailable is unavailable')


def available_storage(descriptor):
    usage = os.fstatvfs(descriptor)
    require(not usage.f_flag & os.ST_RDONLY, 'VM storage is read-only')
    return usage.f_bavail * usage.f_frsize


def storage_device():
    """Return the mounted SSD's device number, or refuse.

    Nothing here creates the mount point, so an absent disk can never be replaced by a
    directory on the root filesystem.
    """
    require(os.geteuid() != 0 and os.getegid() != 0, 'host root is forbidden')
    mounts = [line.split() for line in Path('/proc/self/mountinfo').read_text().splitlines()]
    mounts = [fields for fields in mounts if fields[4] == str(STORAGE_MOUNT)]
    require(mounts, f'VM refused: {STORAGE_MOUNT} is not mounted; '
            'no other filesystem may hold VM storage')
    # The last record is the topmost mount; the device comparison below confirms it.
    fields = mounts[-1]
    filesystem, _, super_options = fields[fields.index('-') + 1:]
    require(fields[3] == '/' and filesystem == 'ext4'
            and {'rw', 'nosuid', 'nodev'} <= set(fields[5].split(','))
            and 'rw' in super_options.split(','),
            f'VM refused: {STORAGE_MOUNT} is not the writable ext4 nosuid,nodev SSD')
    device = os.makedev(*map(int, fields[2].split(':')))
    require(STORAGE_MOUNT.lstat().st_dev == device != Path('/').stat().st_dev,
            f'VM refused: {STORAGE_MOUNT} does not resolve to its own filesystem')
    return device


def require_memory(memory_mib):
    # Scratch is on the SSD and costs no RAM. The overlay bypasses the page cache, and
    # `check` writes the prepared files out, so this run's cached pages can all be dropped
    # at once and MemAvailable counts them correctly. Guest RAM and QEMU itself remain.
    required = memory_mib * 1024 ** 2 + OVERHEAD + HEADROOM
    available = available_memory()
    require(available >= required,
            f'VM refused: RAM requires {required // 1024 ** 2} MiB including overhead '
            f'and headroom; only {available // 1024 ** 2} MiB available')


def require_storage(descriptor, growth):
    required = growth + STORAGE_HEADROOM
    available = available_storage(descriptor)
    require(available >= required,
            f'VM refused: the SSD requires {required // 1024 ** 2} MiB free including '
            f'headroom; only {available // 1024 ** 2} MiB available')


def private_directory(path, device, expected=None):
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        metadata = os.fstat(descriptor)
        require((metadata.st_uid, metadata.st_gid, stat.S_IMODE(metadata.st_mode))
                == (os.geteuid(), os.getegid(), 0o700), f'{path} is not private to this user')
        require(Path(path).resolve() == Path(path), f'{path} is not canonical')
        require(metadata.st_dev == device, f'{path} is not on the VM storage filesystem')
        if expected is not None:
            require(f'{metadata.st_dev}:{metadata.st_ino}' == expected,
                    f'{path} is not the directory that was created')
        return descriptor
    except BaseException:
        os.close(descriptor)
        raise


def private_root(path, device):
    # The private project directory keeps every other user away from all of its children.
    os.close(private_directory(STORAGE_PROJECT, device))
    try:
        path.mkdir(mode=0o700)
    except FileExistsError:
        pass
    return private_directory(path, device)


def private_workspace(path, device, expected):
    require(Path(path).parent == WORKSPACE_ROOT, f'{path} is not a VM workspace')
    return private_directory(path, device, expected)


def hold(descriptor, path, refusal):
    """Lock the file that the caller opened, without waiting.

    The lock belongs to that open file, not to this process: it lasts until the launcher
    and every child that inherited the descriptor have closed it.
    """
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        raise ValueError(refusal) from None
    held, current = os.fstat(descriptor), os.stat(path, follow_symlinks=False)
    require((held.st_dev, held.st_ino) == (current.st_dev, current.st_ino)
            and held.st_uid == os.geteuid(), f'{path} is not the file that was locked')


def locate():
    device = storage_device()
    for root in (WORKSPACE_ROOT, RUN_ROOT):
        os.close(private_root(root, device))
        print(root)
    print(HEAVY_SLOT)


def admit(memory_mib, profile):
    scratch_limit, _ = storage_limits(profile, memory_mib)
    device = storage_device()
    require_memory(memory_mib)
    descriptor = private_root(WORKSPACE_ROOT, device)
    try:
        require_storage(descriptor, scratch_limit)
    finally:
        os.close(descriptor)


def preflight(memory_mib, profile, slot):
    storage_device()
    # Take the slot first, so that the memory reading cannot race another admitted job.
    hold(slot, HEAVY_SLOT,
         f'VM refused: the RAM-heavy slot {HEAVY_SLOT} is held. This launcher takes it '
         'itself: do not hold it around this command, and retry when the current job ends')
    admit(memory_mib, profile)


def reserve(memory_mib, profile, root):
    admit(memory_mib, profile)
    hold(root, WORKSPACE_ROOT, 'VM refused: a live VM run still owns the workspace root')
    retained = sorted(os.listdir(root))
    require(not retained,
            f'VM refused: an earlier workspace remains in {WORKSPACE_ROOT}: {retained[:4]}. '
            'Its run did not finish its cleanup; see "Interrupted runs" in scripts/README.md')
    workspace = Path(tempfile.mkdtemp(prefix='run.', dir=WORKSPACE_ROOT))
    metadata = workspace.stat()
    print(workspace)
    print(f'{metadata.st_dev}:{metadata.st_ino}')


def reconcile():
    """Remove the workspaces of runs that are certainly over.

    Every process that writes a workspace inherits the root lock, and a reboot ends them
    all, so holding the lock proves that no such process is left. A workspace is never
    reused: whatever a crash left in it is only deleted.
    """
    device = storage_device()
    root = private_root(WORKSPACE_ROOT, device)
    try:
        hold(root, WORKSPACE_ROOT, 'a live VM run still owns the workspace root')
        for name in sorted(os.listdir(root)):
            workspace = WORKSPACE_ROOT / name
            descriptor = private_workspace(workspace, device, None)
            try:
                metadata = os.fstat(descriptor)
            finally:
                os.close(descriptor)
            subprocess.run(
                ['/usr/bin/python3', '-I', '-S',
                 str(Path(__file__).resolve().with_name('verify-private-tree-closure.py')),
                 '--remove-private-root', str(workspace),
                 '--expected-identity', f'{metadata.st_dev}:{metadata.st_ino}'], check=True)
            print(f'VM_WORKSPACE_RECONCILED={workspace}')
    finally:
        os.close(root)


def write_out(path):
    # MemAvailable counts unwritten file pages as free, but reusing one waits for the disk
    # and stalls every other workload. Pay for that here, before the guest starts.
    for directory, _, files in os.walk(path, followlinks=False):
        for name in files:
            descriptor = os.open(Path(directory) / name,
                                 os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
            try:
                os.fsync(descriptor)
            finally:
                os.close(descriptor)


def check(args):
    scratch_limit, overlay_limit = storage_limits(args.storage_profile, args.memory_mib)
    descriptor = private_workspace(args.workspace, storage_device(), args.identity)
    try:
        # Only QEMU may write after this check. Its hard file limit bounds the remaining
        # growth independently of the polling monitor.
        require(allocation(args.workspace) <= scratch_limit - overlay_limit,
                'prepared inputs leave insufficient overlay capacity')
        write_out(args.workspace)
        require_storage(descriptor, overlay_limit)
        require_memory(args.memory_mib)
    finally:
        os.close(descriptor)


def allocation(path):
    def walk_error(error):
        # Owned descendants can retire during sampling; the workspace must remain.
        if (isinstance(error, FileNotFoundError) and error.filename is not None
                and Path(error.filename) != Path(path)):
            return
        raise error

    total = 0
    entries = 0
    for directory, children, files in os.walk(path, followlinks=False, onerror=walk_error):
        for name in children + files:
            entries += 1
            require(entries <= 256, 'VM workspace inventory exceeds its bound')
            try:
                metadata = (Path(directory) / name).lstat()
            except FileNotFoundError:
                # Boot preparation retires its exact raw/partition files while
                # this observer samples the live workspace.
                continue
            require(metadata.st_dev == Path(path).stat().st_dev
                    and metadata.st_uid == os.geteuid()
                    and metadata.st_gid == os.getegid()
                    and (stat.S_ISDIR(metadata.st_mode)
                         or (stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1)),
                    'VM workspace contains an unexpected object')
            total += metadata.st_blocks * 512
    return total


def publish(path, value):
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(descriptor, 'w') as output:
        json.dump(value, output, sort_keys=True)
        output.write('\n')


def qemu_output_receipt(run):
    try:
        descriptor = os.open(Path(run) / 'storage.qemu-io',
                             os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    except FileNotFoundError:
        return None
    with os.fdopen(descriptor, 'rb') as source:
        metadata = os.fstat(source.fileno())
        require(stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1
                and (metadata.st_uid, metadata.st_gid, stat.S_IMODE(metadata.st_mode))
                == (os.geteuid(), os.getegid(), 0o600)
                and 0 < metadata.st_size <= 4096, 'QEMU output receipt authority differs')
        data = source.read(4097)
        require(len(data) == metadata.st_size, 'QEMU output receipt size differs')
    value = json.loads(data)
    require(isinstance(value, dict)
            and set(value) == {'qemu_pid', 'returncode', 'write_bytes'}
            and all(type(value[key]) is int for key in value),
            'QEMU output receipt shape differs')
    require(value['qemu_pid'] > 0 and -64 <= value['returncode'] <= 255
            and value['write_bytes'] >= 0 and value['write_bytes'] % 512 == 0,
            'QEMU output receipt values differ')
    return value


def run_qemu(args):
    _, overlay_limit = storage_limits(args.storage_profile, args.memory_mib)
    require(args.qemu and args.qemu[0] == '/usr/bin/qemu-system-x86_64',
            'storage supervisor requires the fixed QEMU executable')
    require(Path(args.qmp) == Path(args.run) / 'qmp.sock', 'QMP path differs')
    require(signal.getsignal(signal.SIGCHLD) == signal.SIG_DFL,
            'QEMU supervisor requires waitable children')
    # The shared guest RAM memfd must be sized before lowering RLIMIT_FSIZE.
    # -S prevents guest disk writes until the final hard limit is installed.
    initial_limit = max(overlay_limit, args.memory_mib * 1024 ** 2)
    resource.setrlimit(resource.RLIMIT_FSIZE, (initial_limit, initial_limit))
    output_before = resource.getrusage(resource.RUSAGE_CHILDREN).ru_oublock
    child = None
    child_identity = None
    cancelled = False
    qmp_channel = None
    handlers = {}

    def cancel(signum, frame):
        nonlocal cancelled
        cancelled = True
        if child_identity is not None:
            try:
                signal.pidfd_send_signal(child_identity, signum)
            except ProcessLookupError:
                pass
        if qmp_channel is not None and qmp_channel.fileno() >= 0:
            try:
                qmp_channel.shutdown(socket.SHUT_RDWR)
            except OSError as error:
                if error.errno != errno.ENOTCONN:
                    raise

    try:
        for signum in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            handlers[signum] = signal.signal(signum, cancel)
        require(not cancelled, 'QEMU startup cancelled')
        # Cancellation during creation is latched until Popen returns the
        # waitable child. Every subsequent failure retains cleanup ownership.
        child = subprocess.Popen(args.qemu + ['-S'], close_fds=False)
        child_identity = os.pidfd_open(child.pid)
        deadline = time.monotonic() + 15
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as channel:
            qmp_channel = channel
            channel.settimeout(10)
            while True:
                require(not cancelled, 'QEMU startup cancelled')
                try:
                    metadata = Path(args.qmp).lstat()
                    require(stat.S_ISSOCK(metadata.st_mode) and metadata.st_uid == os.geteuid()
                            and metadata.st_gid == os.getegid()
                            and stat.S_IMODE(metadata.st_mode) & 0o077 == 0,
                            'QMP is not the owned private socket')
                    channel.connect(args.qmp)
                    break
                except (FileNotFoundError, ConnectionRefusedError):
                    require(time.monotonic() < deadline, 'paused QEMU QMP startup timed out')
                    time.sleep(0.05)
            with channel.makefile('rb') as incoming:
                def receive():
                    require(not cancelled, 'QEMU startup cancelled')
                    line = incoming.readline(65537)
                    require(not cancelled, 'QEMU startup cancelled')
                    require(line.endswith(b'\n') and len(line) <= 65536, 'QMP frame differs')
                    value = json.loads(line)
                    require(isinstance(value, dict), 'QMP response is not an object')
                    return value

                def execute(name):
                    require(not cancelled, 'QEMU startup cancelled')
                    channel.sendall(json.dumps({'execute': name, 'id': name}).encode() + b'\n')
                    for _ in range(16):
                        value = receive()
                        if value.get('id') == name:
                            require('return' in value and 'error' not in value, 'QMP command failed')
                            return value['return']
                        require('event' in value, 'unexpected QMP response')
                    raise ValueError('QMP event budget exceeded')

                require('QMP' in receive(), 'QMP greeting is absent')
                execute('qmp_capabilities')
                require(execute('query-status').get('status') in ('prelaunch', 'paused'),
                        'guest ran before its storage limit was installed')
                require(not cancelled, 'QEMU storage admission cancelled')
                # This remains our unreaped direct child: its PID cannot be
                # recycled between the process proof and prlimit syscall.
                resource.prlimit(child.pid, resource.RLIMIT_FSIZE, (overlay_limit, overlay_limit))
                require(resource.prlimit(child.pid, resource.RLIMIT_FSIZE)
                        == (overlay_limit, overlay_limit),
                        'QEMU hard file limit differs')
                publish(Path(args.run) / 'storage.limit', {
                    'qemu_pid': child.pid, 'hard_file_limit_bytes': overlay_limit,
                    'storage_profile': args.storage_profile,
                    'guest_memory_mib': args.memory_mib, 'guest_started_paused': True,
                    'limit_installed_before_guest_execution': True,
                })
                execute('cont')
        exited = select.poll()
        exited.register(child_identity, select.POLLIN)
        while not cancelled:
            if exited.poll(100):
                return child.wait()
        raise ValueError('QEMU run cancelled')
    finally:
        if child is not None and child_identity is None:
            # SIGCHLD remains waitable: this unreaped direct child's PID cannot
            # be reused if acquiring its pidfd failed.
            child.kill()
            child.wait()
        if child is not None and child.returncode is None:
            try:
                signal.pidfd_send_signal(child_identity, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                child.wait(timeout=5)
            except subprocess.TimeoutExpired:
                try:
                    signal.pidfd_send_signal(child_identity, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                child.wait()
        for signum, handler in handlers.items():
            signal.signal(signum, handler)
        if child_identity is not None:
            os.close(child_identity)
        # This supervisor creates and waits for only this child. Linux accounts
        # its output in 512-byte blocks; no PID-file process lookup is needed.
        if child is not None:
            output_blocks = resource.getrusage(resource.RUSAGE_CHILDREN).ru_oublock - output_before
            require(output_blocks >= 0, 'QEMU child output accounting decreased')
            publish(Path(args.run) / 'storage.qemu-io', {
                'qemu_pid': child.pid, 'returncode': child.returncode,
                'write_bytes': output_blocks * 512,
            })


def watch(args):
    scratch_limit, overlay_limit = storage_limits(args.storage_profile, args.memory_mib)
    descriptor = private_workspace(args.workspace, storage_device(), args.identity)
    require(os.getppid() == args.parent, 'storage monitor is not the harness child')
    parent = os.pidfd_open(args.parent)
    poll = select.poll()
    poll.register(parent, select.POLLIN)
    began = time.monotonic()
    peak = 0
    overlay_peak = 0
    overlay_reclaimed = 0
    minimum_memory = available_memory()
    minimum_storage = available_storage(descriptor)
    samples = 0
    qemu_io = None
    durable_peak = 0
    reason = 'completed'
    try:
        publish(args.ready, {'workspace': args.workspace, 'identity': args.identity})
        while True:
            private = os.stat(args.workspace, follow_symlinks=False)
            require(f'{private.st_dev}:{private.st_ino}' == args.identity,
                    'live VM workspace identity changed')
            used = allocation(args.workspace)
            peak = max(peak, used)
            overlay = Path(args.workspace) / 'overlay.qcow2'
            if overlay.exists():
                overlay_allocated = overlay.stat().st_blocks * 512
                overlay_peak = max(overlay_peak, overlay_allocated)
                overlay_reclaimed = max(overlay_reclaimed, overlay_peak - overlay_allocated)
            minimum_memory = min(minimum_memory, available_memory())
            minimum_storage = min(minimum_storage, available_storage(descriptor))
            durable = 0
            for entry in Path(args.run).rglob('*'):
                try:
                    metadata = entry.lstat()
                except FileNotFoundError:
                    # Owned sockets and diagnostics can retire between samples.
                    continue
                if stat.S_ISREG(metadata.st_mode):
                    durable += metadata.st_blocks * 512
            durable_peak = max(durable_peak, durable)
            samples += 1
            if (used > scratch_limit or minimum_memory < HEADROOM
                    or minimum_storage < STORAGE_HEADROOM):
                reason = ('scratch-budget' if used > scratch_limit else 'memory-headroom'
                          if minimum_memory < HEADROOM else 'storage-headroom')
                signal.pidfd_send_signal(parent, signal.SIGTERM)
                break
            if Path(args.stop).exists():
                # The controller writes stop only after joining the supervisor,
                # so its receipt is complete. A missing observation stays unavailable.
                qemu_io = qemu_output_receipt(args.run)
                break
            if poll.poll(100):
                reason = 'harness-owner-exited'
                break
    except BaseException as error:
        reason = f'{type(error).__name__}: {error}'
        if not poll.poll(0):
            signal.pidfd_send_signal(parent, signal.SIGTERM)
    finally:
        publish(args.receipt, {
            'storage': str(STORAGE_MOUNT), 'workspace': args.workspace,
            'identity': args.identity, 'scratch_limit_bytes': scratch_limit,
            'storage_profile': args.storage_profile, 'overlay_limit_bytes': overlay_limit,
            'headroom_bytes': HEADROOM, 'storage_headroom_bytes': STORAGE_HEADROOM,
            'guest_memory_mib': args.memory_mib,
            'peak_allocated_bytes': peak, 'overlay_peak_allocated_bytes': overlay_peak,
            'overlay_reclaimed_from_peak_bytes': overlay_reclaimed,
            'minimum_mem_available_bytes': minimum_memory,
            'minimum_storage_available_bytes': minimum_storage, 'samples': samples,
            'observed_qemu_block_write_bytes': qemu_io['write_bytes'] if qemu_io else None,
            'qemu_io': qemu_io,
            'qemu_io_source': 'supervisor-waited-child-rusage' if qemu_io else 'unavailable',
            'durable_run_peak_allocated_bytes': durable_peak,
            'elapsed_seconds': round(time.monotonic() - began, 3), 'reason': reason,
        })
        os.close(parent)
        os.close(descriptor)
    require(reason == 'completed', f'VM storage guard refused the run: {reason}')


def main():
    require(os.geteuid() != 0 and os.getegid() != 0, 'host root is forbidden')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=('locate', 'preflight', 'reserve', 'check',
                                              'watch', 'run', 'reconcile'))
    parser.add_argument('--memory-mib', type=int)
    parser.add_argument('--storage-profile',
                        choices=('standard', 'hbb-common-fs', 'linux-logind', 'cpace-recovery-tests',
                                 'flutter-credential-dialog', 'flutter-dialog-tests', 'flutter-keyboard-layout', 'flutter-locales', 'flutter-divider', 'flutter-password-fields', 'flutter-file-columns', 'flutter-file-progress', 'flutter-peer-search', 'flutter-audio-input', 'linux-service-build',
                                 'ledger-token-count', 'authority-smoke', 'fixed-archive-tests', 'x11-focus', 'x11-key-input', 'linux-parent-libtest',
                                 'pake-timing', 'pake-allocation', 'main-config-key', 'language-selection', 'windows-pointer', 'linux-resource-limits', 'linux-resolution-lifetime', 'fusermount-process', 'xrandr-acquisition',
                                 'linux-service-uid-tests', 'audio-buffer', 'audio-mailbox', 'file-block', 'control-egress', 'clipboard-response',
                                 'linux-service-receiver', 'linux-flutter-build', 'linux-flutter-replay', 'installer-package',
                                 'linux-flutter-engine-prepare', 'linux-flutter-engine-build',
                                 'android-storage-key', 'android-app', 'android-replay', 'linux-flutter-suspend', 'media-kernel-tests', 'media-nokhwa',
                                 'debian-package-tests', 'protobuf-parser', 'tcp-key-transition'),
                        default='standard')
    parser.add_argument('--slot-fd', type=int)
    parser.add_argument('--root-fd', type=int)
    parser.add_argument('--workspace')
    parser.add_argument('--identity')
    parser.add_argument('--parent', type=int)
    parser.add_argument('--run')
    parser.add_argument('--ready')
    parser.add_argument('--stop')
    parser.add_argument('--receipt')
    parser.add_argument('--qmp')
    parser.add_argument('--qemu', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.operation == 'locate':
        return locate()
    if args.operation == 'reconcile':
        return reconcile()
    require(args.memory_mib is not None and 2048 <= args.memory_mib <= 24576,
            'guest memory is outside the fixed profile bounds')
    storage_limits(args.storage_profile, args.memory_mib)
    if args.operation == 'preflight':
        preflight(args.memory_mib, args.storage_profile, args.slot_fd)
    elif args.operation == 'reserve':
        reserve(args.memory_mib, args.storage_profile, args.root_fd)
    elif args.operation == 'check':
        check(args)
    elif args.operation == 'watch':
        watch(args)
    else:
        result = run_qemu(args)
        raise SystemExit(result if result >= 0 else 128 - result)


if __name__ == '__main__':
    main()
