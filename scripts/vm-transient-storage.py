#!/usr/bin/env python3
"""Ordinary-user SSD workspace admission and monitoring for owned QEMU runs."""
import argparse
import contextlib
import ctypes
import errno
import fcntl
import json
import math
import os
from pathlib import Path
import pwd
import re
import select
import signal
import resource
import socket
import stat
import subprocess
import sys
import time

MIB = 1024 ** 2
GIB = 1024 ** 3
SCRATCH_LIMIT = 16 * GIB
# RAM left for the other workloads on this machine, and for QEMU and its helpers.
HEADROOM = 6 * GIB
OVERHEAD = GIB
# Disk space left for the other projects on the shared SSD.
STORAGE_HEADROOM = 64 * GIB
# The guest can write to these through its shares, so the monitor bounds them: the published
# artifact (the largest accepted capsule holds 2 GiB) and the run diagnostics.
RESULT_LIMIT = 3 * GIB
DIAGNOSTIC_LIMIT = GIB
SHARE_ENTRIES = 16384
# The overlay may be written once at a pessimistic rate, far below what the SSD sustains.
OVERLAY_RATE = 128 * 1024 ** 2
# Runs that may overlap, how long a run may wait for its turn, and how long later runs may
# pass the first one in the queue while it does not fit.
MAX_RUNS = 6
WAIT_SECONDS = 6 * 3600
PASS_SECONDS = 10 * 60
# How long a waiting run still counts as fitting after it stopped to fit. The use of other
# projects changes all the time, and an ended guest's memory comes back after its process is gone.
FIT_SECONDS = 60
# How long a step that has no other limit waits for the queue lock.
LOCK_SECONDS = 30
# How long memory or disk may run short before a run stops, unless half of the headroom is gone;
# how much longer a run waits for each younger guest that can end the shortage, normally and
# with half of the headroom gone; and how long the memory of an ended guest takes to come back.
SHORTAGE_SECONDS = 3
TURN_SECONDS = 10
URGENT_TURN_SECONDS = 2
RETURN_SECONDS = 2
POLL_SECONDS = 1
# These compare timings to find leaks. The noise of a second guest could hide one unnoticed.
ALONE_PROFILES = ('pake-timing',)
# EX_TEMPFAIL: resources are taken or short, nothing was tested, and a retry may succeed.
NOT_ADMITTED = 75
# As for other wrong usage: nothing was tested, and a retry cannot succeed.
WRONG_USAGE = 2

def chosen_place():
    """The file that names the folder for everything large, and that folder, or None if there is no such file."""
    try:
        file = Path(pwd.getpwuid(os.getuid()).pw_dir) / '.config/rustdesk-build-folder'
        return file, Path(file.read_text().strip())
    except (KeyError, FileNotFoundError, NotADirectoryError, PermissionError):
        return None, None


# The only definition of where everything large lives; the shell reads it through `locate`. Without a file that names a
# folder, it is the disk of the computer on which this fork is made.
PLACE_FILE, PLACE = chosen_place()
STORAGE_MOUNT = Path('/media/user/EDK8')
STORAGE_PROJECT = PLACE or STORAGE_MOUNT / 'rustdesk_fork'
WORKSPACE_ROOT = STORAGE_PROJECT / 'vm/workspaces'
RUN_ROOT = STORAGE_PROJECT / 'vm/runs'
HEAVY_SLOT = STORAGE_PROJECT / 'locks/heavy.lock'
ARTIFACT_ROOT = STORAGE_PROJECT / 'vm/artifacts'
QUEUE_ROOT = STORAGE_PROJECT / 'vm/queue'
# Launchers from before the queue used eight characters.
WORKSPACE_NAME = re.compile(r'run\.([A-Za-z0-9]{10}|[A-Za-z0-9_]{8})')
TICKET_NAME = re.compile(r'ticket\.[A-Za-z0-9]{10}')
RECORD_BYTES = 4096
PR_SET_PDEATHSIG = 1
LIBC = ctypes.CDLL(None, use_errno=True)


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
    if profile == 'libyuv-port':
        require(memory_mib == 8192, 'the libyuv port test requires its 8 GiB guest')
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
    if profile == 'linux-flutter-replay':
        require(memory_mib == 10240, f'{profile} requires its 10 GiB guest')
        return 7 * GIB, 6 * GIB
    if profile == 'linux-flutter-suspend':
        require(memory_mib == 10240, 'viewer suspension requires its 10 GiB guest')
        # Retained-app, single-lifecycle replay: one GiB beside the bounded overlay.
        return 6 * GIB, 5 * GIB
    if profile in ('main-config-key', 'language-selection', 'windows-pointer', 'linux-resolution-lifetime', 'fusermount-process', 'linux-service-uid-tests',
                   'audio-buffer', 'audio-mailbox', 'file-block', 'control-egress',
                   'debian-package-tests'):
        require(memory_mib == 2048, f'{profile} storage profile requires its 2 GiB guest')
        return 6 * GIB, 4 * GIB
    if profile in ('xrandr-acquisition', 'pake-timing', 'pake-allocation'):
        require(memory_mib == 4096, f'{profile} requires its 4 GiB guest')
        return 6 * GIB, 4 * GIB
    if profile == 'gradle-discovery':
        require(memory_mib == 8192, 'Gradle discovery requires its 8 GiB guest')
        # Builder image 2, SDK copies 2, toolchains 4, Gradle home 4 and build outputs 1 GiB.
        return 18 * GIB, 16 * GIB
    if profile == 'engine-sources':
        require(memory_mib == 4096, 'engine source acquisition requires its 4 GiB guest')
        # Five stages leave their data in one overlay; the graph alone unpacks about 4 GiB.
        return 16 * GIB, 14 * GIB
    if profile == 'image-build':
        require(memory_mib == 4096, 'building an image requires its 4 GiB guest')
        # BuildKit and Docker each unpack the image; the largest one, with the one below it, has 5 GiB.
        return 16 * GIB, 14 * GIB
    require(profile == 'standard', 'unknown VM storage profile')
    return SCRATCH_LIMIT, 8 * GIB


class NotAdmitted(ValueError):
    status = NOT_ADMITTED


class CalledWithSlot(NotAdmitted):
    status = WRONG_USAGE


def require(condition, message):
    if not condition:
        raise ValueError(message)


def admit_only(condition, message):
    if not condition:
        raise NotAdmitted(message)


def die_with(parent):
    """Have the kernel kill this process when its parent dies, or refuse if it already has."""
    require(LIBC.prctl(PR_SET_PDEATHSIG, int(signal.SIGKILL), 0, 0, 0) == 0,
            'cannot bind the process to its parent')
    require(os.getppid() == parent, 'the parent of this VM process is gone')


def process_fields(pid):
    # The parenthesized name may contain anything; the fixed fields follow its last ')'.
    return Path(f'/proc/{pid}/stat').read_text().rpartition(')')[2].split()


def process_start(pid):
    return int(process_fields(pid)[19])


def lock_name(path):
    target = os.stat(path, follow_symlinks=False)
    return f'{os.major(target.st_dev):02x}:{os.minor(target.st_dev):02x}:{target.st_ino}'


def holds_lock(pid, path, kind=''):
    """Whether a process has an open file that owns a lock on `path`, of one kind if given."""
    lock = lock_name(path)
    gone = (FileNotFoundError, PermissionError, ProcessLookupError)
    try:
        descriptors = os.listdir(f'/proc/{pid}/fdinfo')
    except gone:
        return False
    for descriptor in descriptors:
        try:
            lines = Path(f'/proc/{pid}/fdinfo/{descriptor}').read_text().splitlines()
        except gone:
            # This descriptor closed during the scan; the others still count.
            continue
        if any(line.startswith('lock:') and 'FLOCK' in line and kind in line and lock in line.split()
               for line in lines):
            return True
    return False


def ancestors():
    pid = os.getppid()
    while pid > 1:
        yield pid
        pid = int(process_fields(pid)[1])


def other_holders(ticket, excluded):
    """The other processes of this run.

    Every process of a run inherits the open file that owns the lock on its ticket. The lock
    is exclusive, so whoever has that file belongs to that run and to no other.
    """
    return [int(name) for name in os.listdir('/proc')
            if name.isdigit() and int(name) not in excluded and holds_lock(name, ticket)]


def stop_run(ticket):
    """Kill what is left of a run whose launcher died; return when nothing is."""
    if not holds_lock(os.getpid(), ticket):
        return
    while others := other_holders(ticket, {os.getpid()}):
        for pid in others:
            try:
                identity = os.pidfd_open(pid)
            except ProcessLookupError:
                continue
            try:
                # The descriptor pins the process, so this second look cannot be outdated.
                if holds_lock(pid, ticket):
                    signal.pidfd_send_signal(identity, signal.SIGKILL)
            except ProcessLookupError:
                pass
            finally:
                os.close(identity)
        time.sleep(0.02)


def joined(ticket):
    """Refuse to call a run finished while any of its processes is left."""
    deadline = time.monotonic() + 10
    excluded = {os.getpid(), *ancestors()}
    while others := other_holders(ticket, excluded):
        require(time.monotonic() < deadline, f'processes of this VM run remain: {others}')
        time.sleep(0.05)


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
    """Return the device number of the disk for everything large, or refuse.

    Nothing here creates the folder or the mount point, so an absent disk can never be replaced by a
    directory on the root filesystem.
    """
    require(os.geteuid() != 0 and os.getegid() != 0, 'host root is forbidden')
    if PLACE:
        require(PLACE.is_absolute() and PLACE.is_dir() and PLACE.resolve() == PLACE,
                f'refused: {PLACE_FILE} has to name a folder that exists, with its whole path and without links: {PLACE}')
        metadata = PLACE.stat()
        require((metadata.st_uid, stat.S_IMODE(metadata.st_mode)) == (os.geteuid(), 0o700),
                f'refused: only you may have access to {PLACE} (chmod 700)')
        return metadata.st_dev
    mounts = [line.split() for line in Path('/proc/self/mountinfo').read_text().splitlines()]
    mounts = [fields for fields in mounts if fields[4] == str(STORAGE_MOUNT)]
    require(mounts, f'VM refused: {STORAGE_MOUNT} is not mounted; no other filesystem may hold VM storage. '
            'On another computer, write the path of your own folder into ~/.config/rustdesk-build-folder '
            '(scripts/README.md, "The first time")')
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


def check_storage():
    """For the programs that a person starts."""
    try:
        storage_device()
    except ValueError as error:
        sys.exit(str(error))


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


def allowance(profile, memory_mib):
    """Seconds that writing the whole overlay to the SSD and sharing the processor with other
    guests may add to a workload's deadline, which is there to end a run that hangs."""
    return storage_limits(profile, memory_mib)[1] // OVERLAY_RATE + 300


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
    for root in (WORKSPACE_ROOT, RUN_ROOT, ARTIFACT_ROOT, QUEUE_ROOT):
        os.close(private_root(root, device))
        print(root)
    print(HEAVY_SLOT)


def inputs():
    """Print the directory whose online/ and .harness-state/ every checkout uses.

    They are bulk data, so they are on the SSD like the workspaces. Both are proven to be real
    private directories there. They are only created on the mounted SSD.
    """
    device = storage_device()
    for name in ('online', '.harness-state'):
        os.close(private_root(STORAGE_PROJECT / name, device))
    print(STORAGE_PROJECT)


# The queue. A launcher owns one ticket: a record in a file that it keeps locked and that every
# process of its run inherits. The ticket is the run's place in the queue, then its memory and
# disk reservation, and the name of its workspace, diagnostics and marker. It counts exactly
# while it is locked, so it ends with the last process of the run and never because of a clock.
#
# Whoever reads or changes tickets holds the queue lock for that moment. Every run also holds
# the RAM-heavy slot in shared mode, so a job that takes the slot exclusively, such as a
# launcher from before the queue, never overlaps with any run.

def uptime():
    # Comparable with process start times, which count from boot as well.
    return time.clock_gettime(time.CLOCK_BOOTTIME)


@contextlib.contextmanager
def queue_lock(seconds=None):
    descriptor = private_root(QUEUE_ROOT, storage_device())
    seconds = LOCK_SECONDS if seconds is None else seconds
    deadline = time.monotonic() + seconds
    try:
        while True:
            try:
                fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                admit_only(time.monotonic() < deadline,
                           f'VM refused: another process has held the lock on {QUEUE_ROOT} for '
                           f'{seconds} seconds; /proc/locks names it, and it may be stopped')
                time.sleep(0.01)
        yield
    finally:
        os.close(descriptor)


def write_ticket(descriptor, record):
    data = json.dumps(record, sort_keys=True).encode()
    require(len(data) <= RECORD_BYTES, 'the queue ticket is too long')
    # One page in one call: a killed writer leaves the old record or the new one.
    written = os.pwrite(descriptor, data.ljust(RECORD_BYTES), 0)
    require(written == RECORD_BYTES, 'the queue ticket was not written')


def read_tickets():
    """The records of all live tickets, in order of arrival. Needs the queue lock."""
    tickets = []
    for name in os.listdir(QUEUE_ROOT):
        if not TICKET_NAME.fullmatch(name):
            continue
        path = QUEUE_ROOT / name
        try:
            descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
        except FileNotFoundError:
            continue
        try:
            data = os.pread(descriptor, RECORD_BYTES, 0).strip()
            try:
                fcntl.flock(descriptor, fcntl.LOCK_SH | fcntl.LOCK_NB)
            except BlockingIOError:
                # An empty live ticket belongs to a launcher that failed to register.
                if data:
                    tickets.append(dict(json.loads(data), name=name))
                continue
            # No process of that run is left. A launcher may be about to register a new ticket.
            if data or time.time() - os.fstat(descriptor).st_mtime > 3600:
                path.unlink()
        finally:
            os.close(descriptor)
    return sorted(tickets, key=lambda ticket: (ticket['arrived'], ticket['name']))


def save_ticket(ticket):
    descriptor = os.open(QUEUE_ROOT / ticket['name'], os.O_RDWR | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        write_ticket(descriptor, ticket)
    finally:
        os.close(descriptor)


def update_ticket(path, **changes):
    with queue_lock():
        record = next(ticket for ticket in read_tickets() if ticket['name'] == Path(path).name)
        save_ticket(record | changes)


def running(tickets):
    """The admitted runs, oldest first."""
    return sorted((ticket for ticket in tickets if ticket['started'] is not None),
                  key=lambda ticket: (ticket['started'], ticket['name']))


GUEST_PROGRAM = 'qemu-system-'


def guests(ticket):
    """The run's QEMU processes. The ticket names one; a launcher with several machines is the parent of all."""
    if ticket['qemu'] is None:
        return
    named, start = ticket['qemu']
    if process_start(named) == start:
        yield named
    else:
        named = None
    for children in Path(f"/proc/{ticket.get('launcher')}/task").glob('*/children'):
        for child in map(int, children.read_text().split()):
            if child != named and Path(os.readlink(f'/proc/{child}/exe')).name.startswith(GUEST_PROGRAM):
                yield child


def resident(ticket):
    """Memory that the run's QEMU has taken, and that MemAvailable therefore lacks already.

    Guest RAM is anonymous or shared memory. MemAvailable counts free pages and file cache, so
    a page that the guest touches leaves it and enters this sum. Only QEMU is counted: an
    exporter maps the same guest pages, and counting them twice would hide a reservation.
    """
    total = 0
    try:
        for pid in guests(ticket):
            status = dict(line.split(':', 1) for line in
                          Path(f'/proc/{pid}/status').read_text().splitlines())
            total += sum(int(status[name].split()[0]) * 1024 for name in ('RssAnon', 'RssShmem'))
    except (FileNotFoundError, ProcessLookupError, KeyError):
        # One has just ended. What the others have taken is counted at the next look.
        pass
    return total


def unclaimed(ticket, used):
    """The part of a reservation that the run may still take out of MemAvailable."""
    return max(ticket['memory'] - used[ticket['name']], 0)


def measure(tickets):
    """Read what the runs use before what is left. A guest that grows in between makes the
    second reading smaller, so the error is always towards refusing."""
    used = {ticket['name']: resident(ticket) for ticket in running(tickets)}
    return used, available_memory()


def arrival(pid):
    return process_start(pid) / os.sysconf('SC_CLK_TCK')


def outside_jobs():
    """Whether a job holds the whole slot, and the blocked requests for it as (arrival, pid).

    The queue must not overtake those: the kernel grants a new shared lock without regard to an
    older exclusive request.
    """
    held, waiters = False, []
    name = lock_name(HEAVY_SLOT)
    for line in Path('/proc/locks').read_text().splitlines():
        fields = line.split()
        if 'FLOCK' not in fields or 'WRITE' not in fields or name not in fields:
            continue
        if '->' not in fields:
            held = True
            continue
        pid = int(fields[fields.index(name) - 1])
        with contextlib.suppress(FileNotFoundError, ProcessLookupError):
            waiters.append((arrival(pid), pid))
    return held, sorted(waiters)


def disturbs(writer, other):
    """Whether a run that must be alone cannot be active beside the other one. One that only changes
    the shared inputs disturbs nobody who said that he does not read them."""
    return not (writer.get('changes_inputs') and other.get('reads_no_inputs'))


def misfit(ticket, tickets, used, available, free):
    """Why this run cannot start beside the active ones, whatever the queue order; or None."""
    active = running(tickets)
    if any(run['writer'] and disturbs(run, ticket) for run in active):
        return 'a run that must be alone is active'
    if ticket['writer'] and any(disturbs(ticket, run) for run in active):
        return 'it must run alone'
    # A launcher of an older commit does not start beside more than one run.
    limit = ticket.get('max_runs', 2)
    if len(active) >= limit:
        return f'{limit} runs are active'
    spare = available - sum(unclaimed(run, used) for run in active) - HEADROOM
    if spare < ticket['memory']:
        return (f"it needs {ticket['memory'] // MIB} MiB; {max(spare, 0) // MIB} MiB are left after "
                'other reservations and headroom')
    if free - sum(run['disk'] for run in active) - STORAGE_HEADROOM < ticket['disk']:
        return 'the SSD lacks room for its scratch and the headroom'
    return None


def fits_alone(ticket, used, available, free):
    """Whether this run could start now if the active ones were over."""
    return misfit(ticket, [], {}, available + sum(used.values()), free) is None


def fits_lately(ticket, used, available, free, now):
    """The same with some patience. If this is not so, it is other projects that keep the run
    out, and it must not hold up anybody."""
    # Launchers of older commits do not record when they fitted.
    fitted = ticket.get('fitted')
    return (fits_alone(ticket, used, available, free)
            or fitted is not None and now - fitted < FIT_SECONDS)


def stopped(ticket):
    """Whether a process that has to start this waiting run is stopped, as by Ctrl-Z."""
    # Launchers of older commits do not name their helper.
    for pid in (ticket['launcher'], ticket.get('helper', ticket['launcher'])):
        with contextlib.suppress(FileNotFoundError, ProcessLookupError):
            if process_fields(pid)[0] in ('T', 't'):
                return True
    return False


def line(ticket, tickets):
    """The waiting runs, in order of arrival. A stopped one keeps its place but holds up nobody."""
    return [other for other in tickets
            if other['started'] is None and (other is ticket or not stopped(other))]


def slot_is_stuck(tickets):
    """Whether a stopped run holds the slot. No exclusive job gets it until that run continues,
    so whoever waited for such a job meanwhile would wait for the stopped run."""
    return any(stopped(ticket) and holds_lock(ticket['launcher'], HEAVY_SLOT)
               for ticket in tickets)


def obstacle(ticket, tickets, used, available, free, outside, now):
    """Why this run may not start now, or None."""
    if stopped(ticket):
        return 'its launcher is stopped'
    first_outside = min((arrived for arrived, _ in outside), default=math.inf)
    if first_outside < ticket['arrived']:
        return 'an earlier job is waiting for the whole machine'
    reason = misfit(ticket, tickets, used, available, free)
    if reason is not None:
        return reason
    waiting = [other for other in line(ticket, tickets) if other['arrived'] <= first_outside]
    first = next(other for other in waiting if fits_lately(other, used, available, free, now))
    overdue = first['first_since'] is not None and now - first['first_since'] > PASS_SECONDS
    if overdue and first is not ticket:
        return 'an earlier run has been passed for long enough'
    ready = [other for other in waiting if misfit(other, tickets, used, available, free) is None]
    if not overdue:
        # A run that must be alone is ready only while nothing is active. It goes first then,
        # because the others would have to finish for it once more. Launchers of older commits
        # do not know this rule, and yielding to one of them would leave both waiting.
        ready.sort(key=lambda other: not (other['writer'] and 'max_runs' in other))
    if ready[0] is not ticket:
        return 'another run starts first'
    return None


def free_storage():
    descriptor = private_root(WORKSPACE_ROOT, storage_device())
    try:
        return available_storage(descriptor)
    finally:
        os.close(descriptor)


OUTSIDE_JOB = 'a job outside the queue holds the whole machine'


def try_start(name, slot):
    """Start the run if it may start now. Return the reason why not, or None."""
    with queue_lock(WAIT_SECONDS):
        held, outside = outside_jobs()
        if held:
            return OUTSIDE_JOB
        tickets = read_tickets()
        if slot_is_stuck(tickets):
            outside = []
        ticket = next(ticket for ticket in tickets if ticket['name'] == name)
        used, available = measure(tickets)
        now = uptime()
        free = free_storage()
        reason = obstacle(ticket, tickets, used, available, free, outside, now)
        if fits_alone(ticket, used, available, free):
            ticket['fitted'] = now
        fits = fits_lately(ticket, used, available, free, now)
        # A waiting run keeps the slot shared, so that exclusive jobs that came later do not get
        # in when the active runs end. It lets those in that came earlier.
        overtakes = any(arrived < ticket['arrived'] for arrived, _ in outside)
        if reason is None or fits and not overtakes and not stopped(ticket):
            try:
                fcntl.flock(slot, fcntl.LOCK_SH | fcntl.LOCK_NB)
            except BlockingIOError:
                return OUTSIDE_JOB
        else:
            fcntl.flock(slot, fcntl.LOCK_UN)
        # Not every launcher of an older commit notes this for itself, so anybody does it.
        first = next((other for other in line(ticket, tickets)
                      if fits_lately(other, used, available, free, now)), ticket)
        if first['first_since'] is None:
            first['first_since'] = now
            save_ticket(first)
        if reason is None:
            ticket['started'] = now
        save_ticket(ticket)
        return reason


def preflight(args):
    """Queue for a turn. On return the run is admitted and its reservation counts."""
    storage_device()
    scratch_limit, _ = storage_limits(args.storage_profile, args.memory_mib)
    # Whoever started this command and holds the slot is waiting for us: never wait back.
    if any(holds_lock(pid, HEAVY_SLOT) for pid in ancestors()):
        raise CalledWithSlot(
            f'VM refused: a caller of this command holds the RAM-heavy slot {HEAVY_SLOT}. '
            'The launcher takes the slot itself; run it without holding that lock')
    path = Path(args.ticket)
    require(path.parent == QUEUE_ROOT and TICKET_NAME.fullmatch(path.name),
            f'{path} is not a queue ticket')
    deadline = uptime() + WAIT_SECONDS
    announced = None

    def expired(signum, frame):
        raise NotAdmitted(f'VM refused: no turn within {WAIT_SECONDS // 60} minutes; '
                          f'last reason: {announced}')

    signal.signal(signal.SIGALRM, expired)
    signal.setitimer(signal.ITIMER_REAL, WAIT_SECONDS)
    with queue_lock(WAIT_SECONDS):
        hold(args.ticket_fd, path, 'the queue ticket belongs to another run')
        # Launchers of older commits read this record, so its keys stay. A 'writer' runs alone.
        write_ticket(args.ticket_fd, {
            'arrived': uptime(), 'first_since': None, 'started': None, 'qemu': None,
            'launcher': args.parent, 'helper': os.getpid(), 'label': args.label,
            'checkout': args.checkout,
            'writer': args.writer or args.storage_profile in ALONE_PROFILES,
            'changes_inputs': args.writer and args.storage_profile not in ALONE_PROFILES,
            'reads_no_inputs': args.reads_no_inputs,
            'max_runs': MAX_RUNS,
            'memory': args.memory_mib * MIB + OVERHEAD,
            'disk': scratch_limit + DIAGNOSTIC_LIMIT + RESULT_LIMIT})
    while True:
        reason = try_start(path.name, args.slot_fd)
        if reason is None:
            signal.setitimer(signal.ITIMER_REAL, 0)
            return
        kind = re.sub(r'\d+', '', reason)
        if kind != announced:
            print(f'waiting up to {int(deadline - uptime()) // 60} minutes for a turn: {reason}',
                  file=sys.stderr, flush=True)
            announced = kind
        if reason == OUTSIDE_JOB:
            # The kernel serves blocked requests for one lock in order, so waiting there keeps
            # this run's place among the exclusive requests.
            fcntl.flock(args.slot_fd, fcntl.LOCK_SH)
        else:
            time.sleep(POLL_SECONDS)


def require_room(name, disk):
    """Check once more, before the guest starts, that an admitted run still fits. It keeps its
    place and its reservation for a while if somebody else uses the memory just now."""
    deadline = time.monotonic() + FIT_SECONDS
    while True:
        try:
            return check_room(name, disk)
        except NotAdmitted:
            if time.monotonic() >= deadline:
                raise
            time.sleep(POLL_SECONDS)


def check_room(name, disk):
    """Refuse a run that does not fit any more.

    An older run may count what the younger ones use, because they stop first. What a younger
    run may still take is its own risk; what an older one may still take is not available.
    """
    with queue_lock():
        active = running(read_tickets())
        ticket = next(run for run in active if run['name'] == name)
        used, available = measure(active)
        older, younger = active[:active.index(ticket)], active[active.index(ticket) + 1:]
        available += sum(used[run['name']] for run in younger)
        required = ticket['memory'] + HEADROOM + sum(unclaimed(run, used) for run in older)
        admit_only(available >= required,
                   f'VM refused: RAM requires {required // MIB} MiB including overhead, headroom '
                   f'and older reservations; only {available // MIB} MiB available')
        required = disk + STORAGE_HEADROOM + sum(run['disk'] for run in active if run is not ticket)
        available = free_storage()
        admit_only(available >= required,
                   f'VM refused: the SSD requires {required // MIB} MiB free including '
                   f'headroom and other runs; only {available // MIB} MiB available')


class Shortage:
    """Decides when a run has to stop because the machine runs short of memory or disk.

    Every monitor decides for its own run, from the same data and in the same order, so that as
    few runs as possible stop. A run stops if the shortage would remain without all younger
    guests, or if these had their time to end it, the youngest one first.
    """

    def __init__(self, name):
        self.name, self.guest, self.younger = name, True, {}
        self.since = self.urgent_since = None

    def look(self, now):
        """Note which younger guests hold memory, and how much.

        This needs no queue lock. Whoever had to wait for it could miss a guest that is just ending,
        and stop one run too many. The record of a run does not change once its guest runs.
        """
        guests = {}
        for name in os.listdir(QUEUE_ROOT):
            try:
                record = json.loads((QUEUE_ROOT / name).read_bytes())
            except (FileNotFoundError, ValueError):
                continue  # gone, or not written completely yet
            if record['started'] is not None and (amount := resident(record)):
                guests[name] = (record['started'], name), amount
        self.guest = self.name in guests
        for name, (age, amount) in guests.items():
            if self.guest and age > guests[self.name][0]:
                known, _ = self.younger.get(name, (0, now))
                self.younger[name] = max(known, amount), now

    def must_stop(self, memory, storage):
        now = time.monotonic()
        short = memory < HEADROOM or storage < STORAGE_HEADROOM
        urgent = memory < HEADROOM // 2 or storage < STORAGE_HEADROOM // 2
        # Each has its own clock: nobody has had a turn yet when a shortage becomes urgent.
        self.since = (self.since or now) if short else None
        self.urgent_since = (self.urgent_since or now) if urgent else None
        if not short:
            return False
        self.look(now)
        younger = [amount for amount, seen in self.younger.values() if now - seen < RETURN_SECONDS]
        turns = len(younger) if memory + sum(younger) >= HEADROOM else 0
        # Without a guest there is nothing to give back; the check before its start will refuse.
        return self.guest and (
            now - self.since >= SHORTAGE_SECONDS + turns * TURN_SECONDS
            or urgent and now - self.urgent_since >= turns * URGENT_TURN_SECONDS)


def reserve(args):
    scratch_limit, _ = storage_limits(args.storage_profile, args.memory_mib)
    name = Path(args.ticket).name
    require_room(name, scratch_limit)
    # A launcher from before the queue takes this lock exclusively before it deletes leftovers.
    fcntl.flock(args.root_fd, fcntl.LOCK_SH)
    with queue_lock():
        live = {'run.' + ticket['name'].partition('.')[2] for ticket in read_tickets()}
        retained = sorted(set(os.listdir(WORKSPACE_ROOT)) - live)
        require(not retained,
                f'VM refused: an earlier workspace remains in {WORKSPACE_ROOT}: {retained[:4]}. '
                'Its run did not finish its cleanup; see "Interrupted runs" in scripts/VMS.md')
        workspace = WORKSPACE_ROOT / ('run.' + name.partition('.')[2])
        workspace.mkdir(mode=0o700)
    metadata = workspace.stat()
    print(workspace)
    print(f'{metadata.st_dev}:{metadata.st_ino}')
    print(allowance(args.storage_profile, args.memory_mib))


def reconcile():
    """Remove the workspaces of runs that are certainly over.

    A workspace is created under the queue lock while its ticket is locked, and every process
    that writes it inherits that lock. Without a live ticket of its name it has no owner, and it
    never gets one again. Launchers from before the queue hold the slot exclusively instead, so
    holding it in shared mode rules them out. A workspace is never reused, only deleted.
    """
    device = storage_device()
    slot = os.open(HEAVY_SLOT, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    try:
        try:
            fcntl.flock(slot, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except BlockingIOError:
            raise ValueError(OUTSIDE_JOB) from None
        with queue_lock():
            live = {'run.' + ticket['name'].partition('.')[2] for ticket in read_tickets()}
            names = sorted(set(os.listdir(WORKSPACE_ROOT)) - live)
        foreign = [name for name in names if not WORKSPACE_NAME.fullmatch(name)]
        require(not foreign, f'{WORKSPACE_ROOT} holds entries that are not workspaces: {foreign[:4]}')
        for name in names:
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
        os.close(slot)


def show_queue():
    """Print who runs, who waits, since when, and the reserved and available memory."""
    gib = lambda amount: f'{amount / GIB:.1f} GiB'
    clock = lambda moment: time.strftime('%F %T', time.localtime(time.time() - uptime() + moment))
    with queue_lock():
        tickets = read_tickets()
        used, available = measure(tickets)
        free, (held, outside), now = free_storage(), outside_jobs(), uptime()
    ignored = slot_is_stuck(tickets)
    active = running(tickets)
    waiting = [ticket for ticket in tickets if ticket['started'] is None]
    reserved = sum(ticket['memory'] for ticket in active)
    pending = sum(unclaimed(ticket, used) for ticket in active)
    print(f'memory: available {gib(available)}, reserved {gib(reserved)}, of which not yet used '
          f'{gib(pending)}, headroom {gib(HEADROOM)}, left for a new run '
          f'{gib(max(available - pending - HEADROOM, 0))}')

    def describe(ticket, since):
        return (f"  {ticket['label']}  {ticket['checkout']}  launcher={ticket['launcher']}  "
                f"since {clock(since)} ({int(now - since) // 60} min)  "
                f"memory={gib(ticket['memory'])}")

    def describe_outsider(pid, since):
        try:
            command = Path(f'/proc/{pid}/cmdline').read_bytes().decode(errors='replace')
        except (FileNotFoundError, ProcessLookupError):
            command = 'gone'
        return (f"  outside the queue, for the whole machine: pid={pid} since {clock(since)} "
                f"({int(now - since) // 60} min)  {command.replace(chr(0), ' ')[:160]}")

    exclusive = []
    for pid in map(int, filter(str.isdigit, os.listdir('/proc'))):
        with contextlib.suppress(FileNotFoundError, ProcessLookupError):
            if holds_lock(pid, HEAVY_SLOT, 'WRITE'):
                exclusive.append((arrival(pid), pid))
    print(f'running: {len(active) + held} of {MAX_RUNS}')
    for ticket in active:
        print(describe(ticket, ticket['started']) + f" used={gib(used[ticket['name']])}"
              + (' alone' if ticket['writer'] else ''))
    # Every process of an exclusive job holds the lock; the oldest one names it.
    for since, pid in sorted(exclusive)[:1]:
        print(describe_outsider(pid, since))
    queue = [(arrived, describe_outsider(pid, arrived)) for arrived, pid in outside]
    for ticket in waiting:
        reason = (OUTSIDE_JOB if held else
                  obstacle(ticket, tickets, used, available, free,
                           [] if ignored else outside, now))
        if not fits_alone(ticket, used, available, free):
            reason = f'{reason}; it would not fit alone either'
        queue.append((ticket['arrived'], describe(ticket, ticket['arrived'])
                      + f": {reason or 'starts now'}"))
    print(f'waiting: {len(queue)}')
    for _, line in sorted(queue):
        print(line)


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
        require_room('ticket.' + Path(args.workspace).name.partition('.')[2], overlay_limit)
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


def share_allocation(root):
    """Bytes allocated below a directory that the guest may be filling."""
    def walk_error(error):
        # Entries can retire between samples; a directory that hides its contents is refused.
        if not isinstance(error, FileNotFoundError):
            raise error

    total = 0
    entries = 0
    for directory, children, files in os.walk(root, followlinks=False, onerror=walk_error):
        entries += len(children) + len(files)
        require(entries <= SHARE_ENTRIES, f'{root} holds too many entries')
        for name in files:
            try:
                metadata = (Path(directory) / name).lstat()
            except FileNotFoundError:
                continue
            if stat.S_ISREG(metadata.st_mode):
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


def deadline_owner():
    parent = os.getppid()
    require(os.path.realpath(f'/proc/{parent}/exe') == '/usr/bin/timeout',
            'QEMU supervisor requires its deadline process')
    return parent


def pin_monitor(run):
    """Open the live storage monitor of this run, as its own ready record identifies it."""
    record = json.loads((Path(run) / 'storage.ready').read_bytes())
    monitor = os.pidfd_open(record['pid'])
    try:
        require(process_start(record['pid']) == record['start'], 'the storage monitor is gone')
        return monitor
    except BaseException:
        os.close(monitor)
        raise


def run_qemu(args):
    _, overlay_limit = storage_limits(args.storage_profile, args.memory_mib)
    require(args.qemu and args.qemu[0] == '/usr/bin/qemu-system-x86_64',
            'storage supervisor requires the fixed QEMU executable')
    require(Path(args.qmp) == Path(args.run) / 'qmp.sock', 'QMP path differs')
    require(signal.getsignal(signal.SIGCHLD) == signal.SIG_DFL,
            'QEMU supervisor requires waitable children')
    # No single death can leave a guest running unwatched: the kernel ends this process with
    # its deadline process and QEMU with this process, and this process ends QEMU when the
    # storage monitor exits.
    die_with(deadline_owner())
    supervisor = os.getpid()
    monitor = pin_monitor(args.run)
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
        child = subprocess.Popen(args.qemu + ['-S'], close_fds=False,
                                 preexec_fn=lambda: die_with(supervisor))
        child_identity = os.pidfd_open(child.pid)
        # From here on the reservation counts what this process has not taken yet.
        update_ticket(args.ticket, qemu=[child.pid, process_start(child.pid)])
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
                watched = select.poll()
                watched.register(monitor, select.POLLIN)
                require(not watched.poll(0), 'the storage monitor exited before the guest started')
                execute('cont')
        watched.register(child_identity, select.POLLIN)
        while not cancelled:
            ended = {descriptor for descriptor, _ in watched.poll(100)}
            if child_identity in ended:
                return child.wait()
            require(monitor not in ended, 'the storage monitor exited while the guest ran')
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
        os.close(monitor)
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
    parent = os.pidfd_open(args.parent)
    require(os.getppid() == args.parent, 'storage monitor is not the harness child')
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
    result_peak = 0
    shortage = Shortage(Path(args.ticket).name)
    reason = 'completed'
    try:
        publish(args.ready, {'workspace': args.workspace, 'identity': args.identity,
                             'pid': os.getpid(), 'start': process_start(os.getpid())})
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
            memory, storage = available_memory(), available_storage(descriptor)
            minimum_memory = min(minimum_memory, memory)
            minimum_storage = min(minimum_storage, storage)
            durable_peak = max(durable_peak, share_allocation(args.run))
            if args.results and os.path.lexists(args.results):
                result_peak = max(result_peak, share_allocation(args.results))
            samples += 1
            stop = shortage.must_stop(memory, storage)
            exceeded = [name for name, over in (
                ('scratch-budget', used > scratch_limit),
                ('memory-headroom', stop and memory < HEADROOM),
                ('storage-headroom', stop and storage < STORAGE_HEADROOM),
                ('diagnostic-budget', durable_peak > DIAGNOSTIC_LIMIT),
                ('result-budget', result_peak > RESULT_LIMIT)) if over]
            if exceeded:
                reason = exceeded[0]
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
        if poll.poll(0):
            # The launcher is dead. The kernel has ended the VM and the exporters with it;
            # end its foreground tools too, and hold the locks until nothing is left.
            stop_run(args.ticket)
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
            'diagnostic_limit_bytes': DIAGNOSTIC_LIMIT,
            'result_peak_allocated_bytes': result_peak, 'result_limit_bytes': RESULT_LIMIT,
            'elapsed_seconds': round(time.monotonic() - began, 3), 'reason': reason,
        })
        os.close(parent)
        os.close(descriptor)
    admit_only(reason not in ('memory-headroom', 'storage-headroom'),
               f'VM stopped to keep the {reason}; its results do not count')
    require(reason == 'completed', f'VM storage guard refused the run: {reason}')


def main():
    require(os.geteuid() != 0 and os.getegid() != 0, 'host root is forbidden')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('operation', choices=('locate', 'preflight', 'reserve', 'check', 'watch',
                                              'run', 'bound', 'joined', 'reconcile', 'queue', 'inputs'))
    parser.add_argument('--memory-mib', type=int)
    parser.add_argument('--storage-profile',
                        choices=('standard', 'hbb-common-fs', 'linux-logind', 'cpace-recovery-tests', 'libyuv-port',
                                 'flutter-credential-dialog', 'flutter-dialog-tests', 'flutter-keyboard-layout', 'flutter-locales', 'flutter-divider', 'flutter-password-fields', 'flutter-file-columns', 'flutter-file-progress', 'flutter-peer-search', 'flutter-audio-input', 'linux-service-build',
                                 'ledger-token-count', 'authority-smoke', 'fixed-archive-tests', 'x11-focus', 'x11-key-input', 'linux-parent-libtest',
                                 'pake-timing', 'pake-allocation', 'main-config-key', 'language-selection', 'windows-pointer', 'linux-resolution-lifetime', 'fusermount-process', 'xrandr-acquisition',
                                 'linux-service-uid-tests', 'audio-buffer', 'audio-mailbox', 'file-block', 'control-egress',
                                 'linux-service-receiver', 'linux-flutter-build', 'linux-flutter-replay', 'installer-package',
                                 'linux-flutter-engine-prepare', 'linux-flutter-engine-build',
                                 'android-app', 'android-replay', 'linux-flutter-suspend', 'media-kernel-tests', 'media-nokhwa',
                                 'debian-package-tests', 'protobuf-parser', 'tcp-key-transition',
                                 'gradle-discovery', 'engine-sources', 'image-build'),
                        default='standard')
    parser.add_argument('--ticket')
    parser.add_argument('--ticket-fd', type=int)
    parser.add_argument('--label')
    parser.add_argument('--checkout')
    parser.add_argument('--writer', action='store_true')
    parser.add_argument('--reads-no-inputs', action='store_true')
    parser.add_argument('--slot-fd', type=int)
    parser.add_argument('--root-fd', type=int)
    parser.add_argument('--workspace')
    parser.add_argument('--identity')
    parser.add_argument('--parent', type=int)
    parser.add_argument('--run')
    parser.add_argument('--ready')
    parser.add_argument('--stop')
    parser.add_argument('--receipt')
    parser.add_argument('--results')
    parser.add_argument('--qmp')
    parser.add_argument('--qemu', nargs=argparse.REMAINDER)
    parser.add_argument('--command', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if args.operation == 'locate':
        return locate()
    if args.operation == 'inputs':
        return inputs()
    if args.operation == 'reconcile':
        return reconcile()
    if args.operation == 'queue':
        return show_queue()
    if args.operation == 'joined':
        return joined(args.ticket)
    if args.operation == 'bound':
        die_with(args.parent)
        # Without swap, the kernel ends a process when memory runs out before the monitors could
        # act. Its first choice must be a guest of ours and not another project's process.
        Path('/proc/self/oom_score_adj').write_text('1000')
        # Python ignores these two, and an ignored signal would stay ignored across exec.
        for signum in (signal.SIGPIPE, signal.SIGXFSZ):
            signal.signal(signum, signal.SIG_DFL)
        os.execv(args.command[0], args.command)
    require(args.memory_mib is not None and 2048 <= args.memory_mib <= 24576,
            'guest memory is outside the fixed profile bounds')
    storage_limits(args.storage_profile, args.memory_mib)
    if args.operation == 'preflight':
        die_with(args.parent)
        preflight(args)
    elif args.operation == 'reserve':
        reserve(args)
    elif args.operation == 'check':
        check(args)
    elif args.operation == 'watch':
        watch(args)
    else:
        result = run_qemu(args)
        raise SystemExit(result if result >= 0 else 128 - result)


if __name__ == '__main__':
    try:
        main()
    except NotAdmitted as refusal:
        print(refusal, file=sys.stderr)
        sys.exit(refusal.status)
    except ValueError as refusal:
        sys.exit(str(refusal))
