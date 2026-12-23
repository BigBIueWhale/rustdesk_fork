#!/usr/bin/env python3
"""Exercise the production storage helper natively inside the verifier VM."""
import contextlib
import ctypes
import fcntl
import importlib.util
import io
import json
import os
from pathlib import Path
import random
import select
import signal
import socket
import string
import subprocess
import sys
import tempfile
import threading
import time
from types import SimpleNamespace

# The guest's ext4 root: the production workspace is on ext4 too.
SCRATCH = '/var/tmp'
AT_FDCWD = -100
RENAME_NOREPLACE = 1


def publish(path, value):
    fd, temporary = tempfile.mkstemp(prefix=f'.{path.name}.', dir=path.parent)
    try:
        with os.fdopen(fd, 'w') as output:
            json.dump(value, output)
        rename = ctypes.CDLL(None, use_errno=True).renameat2
        rename.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int,
                           ctypes.c_char_p, ctypes.c_uint]
        rename.restype = ctypes.c_int
        if rename(AT_FDCWD, os.fsencode(temporary), AT_FDCWD, os.fsencode(path),
                  RENAME_NOREPLACE) != 0:
            error = ctypes.get_errno()
            raise OSError(error, os.strerror(error), str(path))
    finally:
        Path(temporary).unlink(missing_ok=True)


def load(helper, base):
    """Load the production helper with its storage location moved into the guest."""
    spec = importlib.util.spec_from_file_location('storage_subject', helper)
    subject = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(subject)
    subject.storage_device = lambda: base.stat().st_dev
    subject.STORAGE_PROJECT = subject.WORKSPACE_ROOT = base
    subject.QUEUE_ROOT, subject.HEAVY_SLOT = base / 'queue', base / 'slot'
    subject.POLL_SECONDS = 0.05
    memory = base / 'available'
    subject.available_memory = lambda: (int(memory.read_text()) if memory.exists()
                                        else 64 * subject.GIB)
    subject.available_storage = lambda descriptor: 256 * subject.GIB
    # The fixture itself takes the place of the deadline process.
    subject.deadline_owner = os.getppid
    return subject


def open_ticket(subject, **fields):
    """Hold a queue ticket as a launcher does; the run lives while the descriptor is open."""
    os.close(subject.private_root(subject.QUEUE_ROOT, subject.storage_device()))
    alphabet = string.ascii_letters + string.digits
    path = subject.QUEUE_ROOT / ('ticket.' + ''.join(random.choices(alphabet, k=10)))
    descriptor = os.open(path, os.O_RDWR | os.O_CREAT | os.O_EXCL, 0o600)
    if fields:
        fcntl.flock(descriptor, fcntl.LOCK_EX)
        now = subject.uptime()
        subject.write_ticket(descriptor, {
            'arrived': now, 'first_since': None, 'started': now, 'qemu': None, 'launcher': os.getpid(),
            'label': 'fixture', 'checkout': 'fixture', 'writer': False,
            'max_runs': subject.MAX_RUNS,
            'memory': 3 * subject.GIB, 'disk': subject.GIB, **fields})
    return path, descriptor


def record_monitor(subject, base, pid):
    publish(base / 'run/storage.ready', {'pid': pid, 'start': subject.process_start(pid)})


def worker(helper, base, scenario):
    base = Path(base)
    subject = load(helper, base)
    run = base / 'run'
    target = run / ('blocked/diagnostic' if scenario == 'permission' else 'transient')
    original_walk = os.walk
    samples = 0
    allocation_fault = False

    def walk(path, *args, **kwargs):
        nonlocal samples, allocation_fault
        if Path(path) == run:
            samples += 1
            if samples == 2:
                publish(base / 'second-sample', {'observed': True})
        for directory, children, files in original_walk(path, *args, **kwargs):
            # Change the real files after native enumeration, before the helper looks at or
            # enters them. No error or stat result is faked.
            if (Path(directory) == run and samples == 1
                    and scenario in ('socket', 'regular', 'permission')):
                if scenario == 'permission':
                    os.chmod(target.parent, 0)
                else:
                    target.unlink()
                publish(base / 'fault', {'scenario': scenario})
            if (Path(directory) == workspace and not allocation_fault
                    and scenario in ('workspace-permission', 'workspace-retired')):
                blocked = workspace / 'blocked'
                if scenario == 'workspace-permission':
                    blocked.chmod(0)
                else:
                    blocked.rmdir()
                allocation_fault = True
                publish(base / 'fault', {'scenario': scenario})
            yield directory, children, files

    # File-lifetime tests run in a 2-GiB guest. Control this separate observation;
    # production thresholds and the outer VM's real admission remain unchanged.
    subject.available_memory = lambda: subject.HEADROOM + (
        -1 if scenario == 'headroom' else 64 * 1024 ** 2)
    subject.available_storage = lambda descriptor: subject.STORAGE_HEADROOM + (
        -1 if scenario == 'storage-headroom' else 64 * 1024 ** 2)
    subject.SHORTAGE_SECONDS, subject.TURN_SECONDS = 0.1, 1
    subject.URGENT_TURN_SECONDS = subject.RETURN_SECONDS = 0.2
    guest = [os.getpid(), subject.process_start(os.getpid())]
    ticket, _ = open_ticket(subject, label='older', qemu=guest)
    if scenario == 'older-yields':
        # Memory is short for as long as the younger guest lives.
        held = open_ticket(subject, label='younger', qemu=guest)[1]
        began = time.monotonic()

        def recovering():
            nonlocal held
            if held is not None and time.monotonic() - began > 0.5:
                os.close(held)
                held = None
            return subject.HEADROOM + (64 * 1024 ** 2 if held is None else -1)

        subject.available_memory = recovering
    if scenario == 'stuck-queue':
        # A process that is stopped in the middle of an admission holds the queue lock.
        stuck = os.open(subject.QUEUE_ROOT, os.O_RDONLY)
        fcntl.flock(stuck, fcntl.LOCK_EX)
        subject.available_memory = lambda: subject.HEADROOM - 1
    if scenario == 'result-budget':
        subject.RESULT_LIMIT = 4096
    if scenario == 'diagnostic-budget':
        subject.DIAGNOSTIC_LIMIT = 4096
    workspace = base / 'workspace'
    identity = workspace.stat()
    os.walk = walk
    try:
        subject.watch(SimpleNamespace(
            memory_mib=2048, storage_profile='ledger-token-count',
            workspace=str(workspace), identity=f'{identity.st_dev}:{identity.st_ino}',
            parent=os.getppid(), run=str(run), ready=str(base / 'ready'),
            stop=str(run / 'stop'), receipt=str(base / 'receipt'), results=str(base / 'results'),
            ticket=os.environ.get('FIXTURE_TICKET', str(ticket))))
    except subject.NotAdmitted as refusal:
        sys.exit(refusal.status)
    finally:
        os.walk = original_walk


def wait_for(path, child):
    deadline = time.monotonic() + 3
    while not path.exists():
        if child.poll() is not None or time.monotonic() >= deadline:
            return False
        time.sleep(0.01)
    return True


def qmp_child(base, scenario):
    base = Path(base)
    term_notification = {'pending': True}

    def stall():
        publish(base / 'running', {'pid': os.getpid()})
        while True:
            signal.pause()

    def term(signum, frame):
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        if not term_notification.pop('pending', False):
            return
        publish(base / 'term', {'signal': signum})
        if scenario in ('graceful', 'startup-launch', 'startup-install', 'monitor-killed'):
            raise SystemExit(0)

    signal.signal(signal.SIGTERM, term)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as channel:
        channel.bind(str(base / 'run/qmp.sock'))
        channel.listen(1)
        connection, _ = channel.accept()
        with connection, connection.makefile('rb') as incoming:
            if scenario == 'startup-greeting':
                stall()
            connection.sendall(b'{"QMP": {}}\n')
            for name in ('qmp_capabilities', 'query-status', 'cont'):
                request = json.loads(incoming.readline(4096))
                assert request == {'execute': name, 'id': name}
                if scenario == 'startup-response':
                    stall()
                result = {'status': 'prelaunch'} if name == 'query-status' else {}
                connection.sendall(json.dumps({'return': result, 'id': name}).encode() + b'\n')
    publish(base / 'running', {'pid': os.getpid()})
    if scenario == 'normal':
        deadline = time.monotonic() + 10
        while not (base / 'release').exists():
            assert time.monotonic() < deadline, 'normal child was not released'
            time.sleep(0.01)
    else:
        while True:
            signal.pause()


def supervisor_worker(helper, base, scenario):
    subject = load(helper, Path(base))
    original = subprocess.Popen
    original_signal = signal.signal
    early = scenario in ('startup-launch', 'startup-install')
    previous = {s: signal.getsignal(s)
                for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP)}

    def launch(argv, **kwargs):
        assert argv == ['/usr/bin/qemu-system-x86_64', '-S']
        if early:
            kwargs.update(stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        child = original([sys.executable, '-B', '-I', '-S', __file__,
                          '--qmp-child', base, scenario], **kwargs)
        if early:
            # Preserve the exact child identity even if the old supervisor dies
            # before Popen returns. The fixture subreaper owns any orphan.
            publish(Path(base) / 'child-created', {'pid': child.pid})
            assert wait_for(Path(base) / 'run/qmp.sock', child), 'early child did not bind'
            if scenario == 'startup-launch':
                os.kill(os.getpid(), signal.SIGTERM)
        return child

    def install(signum, handler):
        if scenario == 'startup-install' and signum == signal.SIGINT and callable(handler):
            raise OSError('injected partial signal-handler installation failure')
        return original_signal(signum, handler)

    # Only executable selection is substituted. The production supervisor owns
    # the real child, pidfd, signals, prlimit, QMP exchange, wait and receipt.
    subject.subprocess.Popen = launch
    if early:
        subject.signal.signal = install
    try:
        result = subject.run_qemu(SimpleNamespace(
            memory_mib=2048, storage_profile='ledger-token-count',
            ticket=str(open_ticket(subject, label='supervised')[0]),
            run=str(Path(base) / 'run'), qmp=str(Path(base) / 'run/qmp.sock'),
            qemu=['/usr/bin/qemu-system-x86_64']))
        raise SystemExit(result if result >= 0 else 128 - result)
    finally:
        subject.subprocess.Popen = original
        subject.signal.signal = original_signal
        if early:
            publish(Path(base) / 'handlers-restored', {
                'restored': all(signal.getsignal(s) == handler
                                for s, handler in previous.items())})


def run_early_supervisor_case(helper, scenario):
    libc = ctypes.CDLL(None, use_errno=True)
    libc.prctl.argtypes = [ctypes.c_int] + [ctypes.c_ulong] * 4
    libc.prctl.restype = ctypes.c_int
    previous = ctypes.c_int()
    assert libc.prctl(37, ctypes.addressof(previous), 0, 0, 0) == 0
    assert libc.prctl(36, 1, 0, 0, 0) == 0  # PR_SET_CHILD_SUBREAPER, guest only.
    supervisor = None
    child_pid = None
    forced = False
    fixture_joined = False
    try:
        with tempfile.TemporaryDirectory(prefix='storage-early.', dir=SCRATCH) as name:
            base = Path(name)
            (base / 'run').mkdir(mode=0o700)
            record_monitor(load(helper, base), base, os.getpid())
            try:
                supervisor = subprocess.Popen(
                    [sys.executable, '-B', '-I', '-S', __file__, '--supervise',
                     helper, name, scenario], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                    umask=0o077)
                output, error = supervisor.communicate(timeout=3)
                assert len(output) + len(error) <= 8192, 'early diagnostics exceed their bound'
                created = base / 'child-created'
                child_pid = json.loads(created.read_bytes())['pid'] if created.exists() else None
                alive = child_pid is not None and Path(f'/proc/{child_pid}').exists()
                receipt_path = base / 'run/storage.qemu-io'
                receipt = json.loads(receipt_path.read_bytes()) if receipt_path.exists() else None
                restored_path = base / 'handlers-restored'
                restored = (json.loads(restored_path.read_bytes())['restored']
                            if restored_path.exists() else False)
                passed = (supervisor.returncode == 1 and restored
                          and not (base / 'run/storage.limit').exists())
                if scenario == 'startup-launch':
                    passed = (passed and child_pid is not None and not alive
                              and receipt is not None and receipt['qemu_pid'] == child_pid
                              and receipt['returncode'] == 0 and (base / 'term').exists())
                else:
                    passed = passed and child_pid is None and receipt is None
            finally:
                if supervisor is not None and supervisor.poll() is None:
                    supervisor.kill()
                    supervisor.communicate(timeout=3)
                # The old supervisor can die before acquiring its child. Adopt
                # and join that exact descendant; never count fixture cleanup
                # as a successful production join.
                created = base / 'child-created'
                if created.exists():
                    child_pid = json.loads(created.read_bytes())['pid']
                    if Path(f'/proc/{child_pid}').exists():
                        forced = True
                        identity = os.pidfd_open(child_pid)
                        try:
                            signal.pidfd_send_signal(identity, signal.SIGKILL)
                            joined, _ = os.waitpid(child_pid, 0)
                            fixture_joined = joined == child_pid
                        finally:
                            os.close(identity)
            return {'case': scenario, 'passed': bool(passed and not forced),
                    'supervisor_exit': supervisor.returncode, 'child_pid': child_pid,
                    'child_alive_after_supervisor': alive, 'handlers_restored': restored,
                    'receipt': receipt, 'fixture_forced_cleanup': forced,
                    'fixture_joined': fixture_joined,
                    'child': 'native-python-qmp-surrogate', 'qemu': 'not-started',
                    'schedule': 'controlled', 'signal': 'native-SIGTERM' if scenario
                    == 'startup-launch' else 'injected-installation-error',
                    'stderr': error.decode(errors='replace')[-2048:]}
    finally:
        assert libc.prctl(36, previous.value, 0, 0, 0) == 0


def run_supervisor_case(helper, scenario):
    child_identity = None
    supervisor = None
    monitor = None
    with tempfile.TemporaryDirectory(prefix='storage-supervisor.', dir=SCRATCH) as name:
        base = Path(name)
        (base / 'run').mkdir(mode=0o700)
        if scenario == 'monitor-killed':
            monitor = subprocess.Popen(['/usr/bin/sleep', '60'])
        record_monitor(load(helper, base), base, monitor.pid if monitor else os.getpid())
        try:
            supervisor = subprocess.Popen(
                [sys.executable, '-B', '-I', '-S', __file__, '--supervise',
                 helper, name, scenario], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                umask=0o077)
            assert wait_for(base / 'running', supervisor), 'native child did not start'
            child_pid = json.loads((base / 'running').read_bytes())['pid']
            child_identity = os.pidfd_open(child_pid)
            began = time.monotonic()
            if scenario == 'supervisor-killed':
                # Only the kernel can end the child now.
                supervisor.kill()
                supervisor.communicate(timeout=3)
                gone = select.select([child_identity], [], [], 3)[0]
                return {'case': scenario, 'passed': bool(gone),
                        'elapsed_seconds': round(time.monotonic() - began, 3)}
            if scenario == 'monitor-killed':
                monitor.kill()
                monitor.wait(timeout=3)
                output, error = supervisor.communicate(timeout=7)
                receipt = json.loads((base / 'run/storage.qemu-io').read_bytes())
                return {'case': scenario, 'elapsed_seconds': round(time.monotonic() - began, 3),
                        'passed': (supervisor.returncode == 1 and receipt['qemu_pid'] == child_pid
                                   and b'the storage monitor exited while the guest ran' in error
                                   and not Path(f'/proc/{child_pid}').exists())}
            if scenario == 'normal':
                publish(base / 'release', {'ready': True})
            else:
                supervisor.send_signal(signal.SIGTERM)
                assert wait_for(base / 'term', supervisor), 'supervisor did not forward TERM'
                if scenario == 'stubborn':
                    supervisor.send_signal(signal.SIGTERM)
            forced = False
            try:
                output, error = supervisor.communicate(timeout=7)
            except subprocess.TimeoutExpired:
                forced = True
                signal.pidfd_send_signal(child_identity, signal.SIGKILL)
                output, error = supervisor.communicate(timeout=3)
            elapsed = time.monotonic() - began
            assert len(output) + len(error) <= 8192, 'supervisor diagnostics exceed their bound'
            receipt = json.loads((base / 'run/storage.qemu-io').read_bytes())
            startup = scenario.startswith('startup-')
            limit = (json.loads((base / 'run/storage.limit').read_bytes())
                     if (base / 'run/storage.limit').exists() else None)
            limit_valid = (limit is None if startup else limit is not None
                           and limit['qemu_pid'] == child_pid
                           and limit['hard_file_limit_bytes'] == 1024 ** 3
                           and limit['limit_installed_before_guest_execution'] is True)
            expected = -signal.SIGKILL if startup or scenario == 'stubborn' else 0
            passed = (not forced and receipt['qemu_pid'] == child_pid
                      and receipt['returncode'] == expected
                      and not Path(f'/proc/{child_pid}').exists()
                      and limit_valid
                      and (supervisor.returncode == 0 if scenario == 'normal'
                           else supervisor.returncode in (0, 1)))
            return {'case': scenario, 'passed': passed,
                    'supervisor_exit': supervisor.returncode,
                    'elapsed_seconds': round(elapsed, 3), 'fixture_forced_cleanup': forced,
                    'receipt': receipt, 'limit': limit, 'child': 'native-python-qmp-surrogate',
                    'children': 'joined', 'qemu': 'not-started',
                    'stderr': error.decode(errors='replace')[-2048:]}
        finally:
            if monitor is not None and monitor.poll() is None:
                monitor.kill()
                monitor.wait(timeout=3)
            if child_identity is not None:
                try:
                    signal.pidfd_send_signal(child_identity, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                os.close(child_identity)
            if supervisor is not None and supervisor.poll() is None:
                supervisor.terminate()
                try:
                    # Production gives its child five seconds before KILL and join.
                    supervisor.communicate(timeout=7)
                except subprocess.TimeoutExpired:
                    supervisor.kill()
                    supervisor.communicate(timeout=3)


def run_case(helper, scenario):
    terms = []
    previous = signal.signal(signal.SIGTERM, lambda signum, frame: terms.append(signum))
    child = None
    endpoint = None
    with tempfile.TemporaryDirectory(prefix='storage-watch.', dir=SCRATCH) as name:
        base = Path(name)
        run = base / 'run'
        run.mkdir(mode=0o700)
        (base / 'workspace').mkdir(mode=0o700)
        hidden_allocation = 0
        if scenario in ('workspace-permission', 'workspace-retired'):
            blocked = base / 'workspace/blocked'
            blocked.mkdir(mode=0o700)
            if scenario == 'workspace-permission':
                (blocked / 'payload').write_bytes(b'x' * 4096)
                hidden_allocation = (blocked / 'payload').stat().st_blocks * 512
                assert hidden_allocation > 0
        keep = run / 'keep'
        keep.write_bytes(b'x' * 4096)
        minimum_allocation = keep.stat().st_blocks * 512
        (base / 'results').mkdir(mode=0o700)
        (base / 'results/artifact').write_bytes(b'x' * 8192)
        target = run / 'transient'
        if scenario == 'socket':
            endpoint = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            endpoint.bind(str(target))
        elif scenario == 'permission':
            (run / 'blocked').mkdir(mode=0o700)
            (run / 'blocked/diagnostic').write_bytes(b'private')
        else:
            target.write_bytes(b'transient')
        try:
            child = subprocess.Popen(
                [sys.executable, '-B', '-I', '-S', __file__, '--worker', helper,
                 str(base), scenario], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            ready = wait_for(base / 'ready', child)
            second_sample = False
            if scenario in ('socket', 'regular', 'workspace-permission', 'workspace-retired', 'older-yields'):
                second_sample = wait_for(base / 'second-sample', child)
                if scenario == 'older-yields':
                    time.sleep(1)
                if second_sample:
                    # This tests receipt consumption, not a QEMU launch/wait.
                    fixture = {'qemu_pid': os.getpid(), 'returncode': 0, 'write_bytes': 0}
                    publish(run / 'storage.qemu-io', fixture)
                    publish(run / 'stop', {'fixture': True})
            output, error = child.communicate(timeout=3)
            assert len(output) + len(error) <= 8192, 'watch diagnostics exceed their bound'
            receipt = json.loads((base / 'receipt').read_bytes())
            fault = (base / 'fault').exists()
            if scenario in ('socket', 'regular', 'workspace-retired'):
                passed = (ready and fault and second_sample and child.returncode == 0
                          and not terms and receipt['reason'] == 'completed'
                          and receipt['qemu_io'] == fixture
                          and receipt['qemu_io_source'] == 'supervisor-waited-child-rusage'
                          and receipt['durable_run_peak_allocated_bytes'] >= minimum_allocation)
            elif scenario == 'older-yields':
                passed = (ready and child.returncode == 0 and not terms
                          and receipt['reason'] == 'completed'
                          and receipt['minimum_mem_available_bytes'] < receipt['headroom_bytes'])
            else:
                permission = scenario in ('permission', 'workspace-permission')
                expected = ('PermissionError:' if permission else
                            'memory-headroom' if scenario in ('headroom', 'stuck-queue') else scenario)
                status = 75 if scenario in ('headroom', 'storage-headroom', 'stuck-queue') else 1
                passed = (ready and child.returncode == status and terms == [signal.SIGTERM]
                          and receipt['reason'].startswith(expected)
                          and receipt['qemu_io'] is None
                          and (fault if permission else not fault))
            return {'case': scenario, 'passed': passed, 'monitor_exit': child.returncode,
                    'signals': terms, 'fault_triggered': fault,
                    'second_sample': second_sample, 'reason': receipt['reason'],
                    'samples': receipt['samples'], 'receipt': receipt,
                    'hidden_allocated_bytes': hidden_allocation,
                    'stderr': error.decode(errors='replace')[-2048:],
                    'filesystem': 'native', 'schedule': 'controlled',
                    'memory_observer': 'fixed', 'qemu_receipt': 'fixture-only',
                    'children': 'joined'}
        finally:
            if child is not None and child.poll() is None:
                child.terminate()
                try:
                    child.communicate(timeout=3)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.communicate(timeout=3)
            if endpoint is not None:
                endpoint.close()
            if (run / 'blocked').exists():
                os.chmod(run / 'blocked', 0o700)
            if (base / 'workspace/blocked').exists():
                os.chmod(base / 'workspace/blocked', 0o700)
            signal.signal(signal.SIGTERM, previous)


def refused(operation, *arguments):
    try:
        operation(*arguments)
    except ValueError as error:
        return str(error)
    return ''


def take(descriptor):
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return False
    return True


def queued_run(helper, base, label, memory_mib, options):
    """Stand in for a launcher: queue, announce the start, and run until told to finish."""
    base = Path(base)
    subject = load(helper, base)
    options = json.loads(options)
    subject.PASS_SECONDS = options.get('pass', 60)
    subject.FIT_SECONDS = options.get('fit', 60)
    if options.get('old'):
        # What a launcher of an older commit does differently.
        write_ticket = subject.write_ticket
        subject.write_ticket = lambda descriptor, record: write_ticket(
            descriptor, {key: value for key, value in record.items() if key != 'max_runs'
                         or record.get('name', path.name) != path.name})
    subject.WAIT_SECONDS = options.get('wait', 60)
    if options.get('lock'):
        with subject.queue_lock():
            publish(base / f'started.{label}', {'pid': os.getpid()})
            signal.pause()
    path, ticket = open_ticket(subject)
    slot = os.open(subject.HEAVY_SLOT, os.O_RDONLY)
    try:
        subject.preflight(SimpleNamespace(
            memory_mib=int(memory_mib), storage_profile=options.get('profile', 'standard'), ticket=str(path),
            ticket_fd=ticket, slot_fd=slot, parent=options.get('launcher', os.getpid()),
            label=label, checkout='fixture',
            writer=options.get('writer', False), reads_no_inputs=options.get('apart', False)))
    except subject.NotAdmitted as refusal:
        publish(base / f'refused.{label}', {'status': refusal.status, 'reason': str(refusal)})
        return
    if options.get('child'):
        os.set_inheritable(ticket, True)
        child = subprocess.Popen(['/usr/bin/sleep', '60'], close_fds=False)
        publish(base / f'child.{label}', {'pid': child.pid})
    publish(base / f'started.{label}', {'pid': os.getpid()})
    while not (base / f'finish.{label}').exists():
        time.sleep(0.02)


class Queue:
    """Drive several stand-in launchers against one queue."""

    def __init__(self, helper, base, available_gib):
        self.helper, self.base, self.runs = helper, base, {}
        self.subject = load(helper, base)
        (base / 'slot').touch(mode=0o600)
        self.memory(available_gib)

    def memory(self, gib):
        """Set MemAvailable to the headroom plus this much."""
        temporary = self.base / 'available.new'
        temporary.write_text(str(int((6 + gib) * 1024 ** 3)))
        os.replace(temporary, self.base / 'available')

    def spawn(self, label, memory_mib=2048, **options):
        self.runs[label] = subprocess.Popen(
            [sys.executable, '-B', '-I', '-S', __file__, '--queued', self.helper, str(self.base),
             label, str(memory_mib), json.dumps(options)], stderr=subprocess.DEVNULL)

    def add(self, label, *memory_mib, **options):
        known = len(self.tickets())
        self.spawn(label, *memory_mib, **options)
        deadline = time.monotonic() + 5
        while len(self.tickets()) <= known and self.runs[label].poll() is None:
            assert time.monotonic() < deadline, f'{label} did not queue'
            time.sleep(0.01)

    def tickets(self):
        with self.subject.queue_lock():
            return self.subject.read_tickets()

    def started(self, label):
        return (self.base / f'started.{label}').exists()

    def starts(self, label):
        assert wait_for(self.base / f'started.{label}', self.runs[label]), f'{label} did not start'

    def waits(self, *labels):
        time.sleep(0.4)
        for label in labels:
            assert not self.started(label), f'{label} started too early'
            assert self.runs[label].poll() is None, f'{label} gave up'

    def keeps_slot(self, label):
        """Wait until this waiting run holds the slot shared."""
        deadline = time.monotonic() + 3
        while not self.subject.holds_lock(self.runs[label].pid, self.subject.HEAVY_SLOT):
            assert time.monotonic() < deadline, f'{label} does not hold the slot'
            time.sleep(0.01)

    def stop(self, process):
        with self.subject.queue_lock():  # so that it does not stop while it holds this lock
            process.send_signal(signal.SIGSTOP)
            while self.subject.process_fields(process.pid)[0] != 'T':
                time.sleep(0.01)

    def outsider(self, *after):
        """An exclusive job outside the queue. It succeeds if none of `after` started before it."""
        time.sleep(0.05)  # the start time of a process has a resolution of 10 ms
        job = subprocess.Popen(
            ['/usr/bin/flock', str(self.base / 'slot'), '/bin/sh', '-c',
             'sleep 0.5; for run; do [ ! -e "$run" ] || exit 1; done', 'sh',
             *(str(self.base / f'started.{label}') for label in after)])
        while not self.subject.outside_jobs()[1]:
            time.sleep(0.01)
        return job

    def finish(self, label):
        publish(self.base / f'finish.{label}', {})
        self.runs[label].wait(timeout=3)

    def close(self):
        for run in self.runs.values():
            if run.poll() is None:
                run.kill()
            run.wait(timeout=3)


@contextlib.contextmanager
def queue_of(helper, available_gib):
    with tempfile.TemporaryDirectory(prefix='storage-queue.', dir=SCRATCH) as name:
        queue = Queue(helper, Path(name), available_gib)
        try:
            yield queue
        finally:
            queue.close()


def run_queue_cases(helper):
    # Every small run reserves 3 GiB and the big one 9 GiB, overhead included.
    with queue_of(helper, 40) as queue:
        for label in 'abcde':
            queue.add(label)
        for label in 'abcd':
            queue.starts(label)
        queue.waits('e')
        queue.finish('b')
        queue.starts('e')

    # A launcher of an older commit starts beside one run only. Others pass it, but not for ever.
    with queue_of(helper, 40) as queue:
        for label in 'ab':
            queue.add(label)
            queue.starts(label)
        queue.add('old', old=True)
        queue.add('c')
        queue.starts('c')
        queue.add('d', **{'pass': 0})
        queue.waits('old', 'd')
        queue.finish('a')
        queue.waits('old', 'd')
        queue.finish('b')
        queue.starts('old')
        queue.starts('d')

    # A run that must be alone starts on the empty machine before the others, so that they need
    # not finish for it once more; but not when the first of them has waited long enough.
    for waited, order in ((60, ('second', 'small')), (0, ('small', 'second'))):
        with queue_of(helper, 40) as queue:
            queue.add('first', writer=True)
            queue.starts('first')
            queue.add('small', **{'pass': waited})
            queue.add('second', writer=True, **{'pass': waited})
            queue.waits('small', 'second')
            queue.finish('first')
            queue.starts(order[0])
            queue.waits(order[1])
            queue.finish(order[0])
            queue.starts(order[1])

    with queue_of(helper, 5) as queue:
        queue.add('a')
        queue.starts('a')
        queue.add('b')
        queue.waits('b')  # 5 GiB are available, but 3 of them are reserved and not yet used
        queue.memory(6)
        queue.starts('b')

    with queue_of(helper, 10) as queue:
        queue.add('a')
        queue.starts('a')
        queue.add('big', 8192)
        queue.add('small')
        queue.starts('small')  # it may pass for a while
        queue.finish('a')
        queue.waits('big')
        queue.finish('small')
        queue.starts('big')

    with queue_of(helper, 10) as queue:
        queue.add('a', **{'pass': 0})
        queue.starts('a')
        queue.add('big', 8192, **{'pass': 0})
        queue.add('small', **{'pass': 0})
        queue.waits('big', 'small')  # nobody may pass the big run any more
        queue.finish('a')
        queue.starts('big')
        queue.waits('small')
        queue.finish('big')
        queue.starts('small')

    with queue_of(helper, 6) as queue:
        queue.add('a', **{'pass': 0})
        queue.starts('a')
        queue.add('big', 8192, **{'pass': 0})
        queue.add('small', **{'pass': 0})
        queue.starts('small')  # the big run would not fit alone either, so it is not delayed
        queue.waits('big')

    # The huge run cannot fit, so the big one behind it is the first that can. No stream of small
    # runs may pass that one for ever.
    with queue_of(helper, 10) as queue:
        queue.add('a', **{'pass': 0})
        queue.starts('a')
        queue.add('huge', 16384, **{'pass': 0})
        queue.add('big', 8192, **{'pass': 0})
        queue.add('small', **{'pass': 0})
        queue.waits('huge', 'big', 'small')
        queue.finish('a')
        queue.starts('big')
        queue.finish('big')
        queue.starts('small')
        queue.waits('huge')

    with queue_of(helper, 40) as queue:
        queue.add('a', 4096, profile='pake-timing')
        queue.starts('a')
        queue.add('b')
        queue.waits('b')  # a second guest would disturb the timings
        queue.finish('a')
        queue.starts('b')
        queue.add('c', 4096, profile='pake-timing')
        queue.waits('c')

    with queue_of(helper, 6) as queue:
        queue.add('a')
        queue.starts('a')
        queue.add('b')
        queue.starts('b')
        queue.add('halted')
        queue.waits('halted')
        queue.keeps_slot('halted')
        queue.stop(queue.runs['halted'])
        outside = queue.outsider()
        queue.add('c')
        queue.finish('a')
        queue.starts('c')  # it passes the stopped run, and the job that this run keeps out
        queue.add('d')
        queue.finish('b')
        queue.starts('d')
        queue.finish('c')
        queue.runs['halted'].send_signal(signal.SIGCONT)
        queue.starts('halted')
        queue.add('e')
        queue.finish('d')
        queue.waits('e')  # the job gets its turn again
        assert outside.poll() is None, 'an exclusive job overlapped a run'
        queue.finish('halted')
        assert outside.wait(timeout=5) == 0
        queue.starts('e')

    # Only the launcher is stopped, not its helper: the run lets the exclusive job in.
    with queue_of(helper, 10) as queue:
        launcher = subprocess.Popen(['/usr/bin/sleep', '60'])
        try:
            queue.add('a')
            queue.starts('a')
            queue.add('big', 8192, launcher=launcher.pid)
            queue.keeps_slot('big')
            queue.stop(launcher)
            outside = queue.outsider('big')
            queue.finish('a')
            assert outside.wait(timeout=5) == 0, 'the run did not release the slot'
            queue.waits('big')
            launcher.send_signal(signal.SIGCONT)
            queue.starts('big')
        finally:
            launcher.kill()
            launcher.wait(timeout=3)

    # The memory that the big run needs is gone for a while, as when another project uses it or
    # an ended guest has not returned it yet.
    with queue_of(helper, 10) as queue:
        queue.add('a', **{'pass': 0})
        queue.starts('a')
        queue.add('big', 8192, **{'pass': 0})
        queue.add('small', **{'pass': 0})
        queue.waits('big', 'small')
        outside = queue.outsider()
        for _ in range(3):
            queue.memory(8)
            queue.waits('big', 'small')
            queue.memory(10)
            time.sleep(0.2)
        queue.memory(8)
        queue.finish('a')
        queue.waits('big', 'small')
        assert outside.poll() is None, 'an exclusive job used the gap'
        queue.memory(10)
        queue.starts('big')
        queue.finish('big')
        queue.starts('small')
        queue.finish('small')
        assert outside.wait(timeout=5) == 0

    with queue_of(helper, 10) as queue:
        queue.add('a', **{'pass': 0})
        queue.starts('a')
        queue.add('big', 8192, **{'pass': 0})
        queue.add('small', fit=1, **{'pass': 0})
        queue.waits('big', 'small')
        queue.memory(8)
        queue.starts('small')  # the memory has been gone for too long
        queue.waits('big')

    with queue_of(helper, 40) as queue:
        queue.add('a', **{'pass': 0})
        queue.starts('a')
        queue.add('writer', writer=True, **{'pass': 0})
        queue.add('b', **{'pass': 0})
        queue.waits('writer', 'b')
        queue.finish('a')
        queue.starts('writer')
        queue.waits('b')
        queue.finish('writer')
        queue.starts('b')

    # Whoever does not read the shared inputs runs beside a change of them, but not beside a timing run.
    with queue_of(helper, 40) as queue:
        queue.add('apart', apart=True)
        queue.starts('apart')
        queue.add('writer', writer=True)
        queue.starts('writer')
        queue.add('later', apart=True)
        queue.starts('later')
        queue.finish('writer')
        queue.add('timing', 4096, profile='pake-timing')
        queue.waits('timing')
        queue.finish('apart')
        queue.finish('later')
        queue.starts('timing')

    with queue_of(helper, 10) as queue:
        queue.add('a')
        queue.starts('a')
        queue.add('big', 8192)
        outside = queue.outsider('b')
        queue.add('b')
        queue.waits('big', 'b')  # b fits, but an older job waits for the whole machine
        queue.finish('a')
        queue.starts('big')  # it was there before that job
        queue.waits('b')
        assert outside.poll() is None, 'a later exclusive job overtook or overlapped a run'
        queue.finish('big')
        assert outside.wait(timeout=5) == 0, 'a run overlapped an exclusive job'
        queue.starts('b')

    with queue_of(helper, 6) as queue:
        queue.add('a', wait=0.3)
        queue.starts('a')
        queue.add('b')
        queue.starts('b')
        queue.add('c', wait=0.3)
        assert wait_for(queue.base / 'refused.c', queue.runs['c'])
        assert json.loads((queue.base / 'refused.c').read_bytes())['status'] == 75
        slot = os.open(queue.base / 'slot', os.O_RDONLY)
        for label in ('a', 'b'):
            queue.finish(label)
        fcntl.flock(slot, fcntl.LOCK_EX)
        queue.add('called')
        queue.runs['called'].wait(timeout=3)
        assert json.loads((queue.base / 'refused.called').read_bytes())['status'] == 2
        os.close(slot)


def shortage_worker(helper, base, label, delay):
    """Stand in for the monitor of one run of a group, and for its guest."""
    base = Path(base)
    subject = load(helper, base)
    subject.SHORTAGE_SECONDS, subject.TURN_SECONDS = 0.5, 1.5
    subject.URGENT_TURN_SECONDS = subject.RETURN_SECONDS = 0.5
    sizes = {'a': 7, 'b': 3, 'c': 2, 'd': 2}
    subject.resident = lambda ticket: 0 if (base / f"gone.{ticket['label']}").exists() else (
        sizes[ticket['label']] * subject.GIB)
    path, _ = open_ticket(subject, label=label, started=float(ord(label)))
    shortage = subject.Shortage(path.name)
    publish(base / f'ready.{label}', {})
    while not (base / 'over').exists():
        # The memory of a guest comes back a moment after its process is gone.
        back = sum(sizes[name] for name in sizes if (base / f'back.{name}').exists())
        left = float((base / 'left').read_text()) + back
        if shortage.must_stop(int(left * subject.GIB), 1 << 60):
            publish(base / f'stopped.{label}', {})
            time.sleep(float(delay))
            publish(base / f'gone.{label}', {})
            time.sleep(0.2)
            publish(base / f'back.{label}', {})
            return
        time.sleep(0.05)


def run_shortage_cases(helper):
    """Four monitors decide at the same time. As few runs as possible stop, the youngest first."""
    with tempfile.TemporaryDirectory(prefix='storage-shortage.', dir=SCRATCH) as name:
        # When a mild shortage becomes urgent, the younger run still has its turn before this one.
        subject = load(helper, Path(name))
        clock = [0.0]
        subject.time = SimpleNamespace(monotonic=lambda: clock[0])
        shortage = subject.Shortage('older')
        shortage.look = lambda now: shortage.younger.update(younger=(5 * subject.GIB, now))
        stops = []
        for clock[0], gib in ((1, 5.5), (3.5, 2.5), (5, 2.5), (5.6, 2.5)):
            stops.append(shortage.must_stop(int(gib * subject.GIB), 1 << 60))
        assert stops == [False, False, False, True], stops
    for left, stop, hangs in (
            (5.5, 'd', ''),     # the youngest makes up for it
            (3.5, 'cd', ''),    # one is not enough
            (2.5, 'cd', ''),    # the same with half of the headroom gone
            (0.5, 'bcd', ''),
            (5.5, 'cd', 'd')):  # the youngest does not end, so the next one has its turn
        with tempfile.TemporaryDirectory(prefix='storage-shortage.', dir=SCRATCH) as name:
            base = Path(name)
            (base / 'left').write_text('7')
            monitors = {label: subprocess.Popen(
                [sys.executable, '-B', '-I', '-S', __file__, '--shortage', helper, name, label,
                 '30' if label in hangs else '0.1']) for label in 'abcd'}
            try:
                for label, monitor in monitors.items():
                    assert wait_for(base / f'ready.{label}', monitor), f'{label} did not start'

                def set_left(gib):
                    (base / 'left.new').write_text(str(gib))
                    os.replace(base / 'left.new', base / 'left')

                set_left(left if left < 3 else 5.5)
                if left > 3:
                    time.sleep(0.2)
                    set_left(7)  # a short dip stops nobody
                    time.sleep(0.6)
                    assert not list(base.glob('stopped.*')), 'a run stopped because of a short dip'
                set_left(left)
                for label in stop:
                    assert wait_for(base / f'stopped.{label}', monitors[label]) or (
                        base / f'stopped.{label}').exists(), f'{label} did not stop'
                time.sleep(1)
                stopped = ''.join(sorted(path.name[-1] for path in base.glob('stopped.*')))
                assert stopped == stop, f'{left} GiB left: stopped {stopped}, expected {stop}'
            finally:
                publish(base / 'over', {})
                for monitor in monitors.values():
                    monitor.kill()
                    monitor.wait(timeout=3)


def run_queue_kill_cases(helper):
    with queue_of(helper, 6) as queue:
        queue.add('a', child=True)
        queue.starts('a')
        queue.add('b')
        queue.starts('b')
        queue.add('dies')
        queue.add('c')
        queue.waits('dies', 'c')
        queue.runs['dies'].kill()  # a waiting launcher leaves the queue
        queue.runs['dies'].wait(timeout=3)
        assert len(queue.tickets()) == 3
        queue.spawn('holder', lock=True)  # a helper that dies in the middle of an admission
        queue.starts('holder')
        lock = os.open(queue.subject.QUEUE_ROOT, os.O_RDONLY)
        assert not take(lock), 'the queue lock was not held'
        queue.runs['holder'].kill()
        queue.runs['holder'].wait(timeout=3)
        deadline = time.monotonic() + 3  # the waiting runs take it for a moment, too
        while not take(lock):
            assert time.monotonic() < deadline, 'a dead helper kept the queue lock'
            time.sleep(0.01)
        os.close(lock)
        queue.runs['a'].kill()  # a running one keeps its reservation while a child is left
        queue.runs['a'].wait(timeout=3)
        queue.waits('c')
        os.kill(json.loads((queue.base / 'child.a').read_bytes())['pid'], signal.SIGKILL)
        queue.starts('c')


def run_accounting_case(helper):
    """Real guest-like memory moves from the reservation to MemAvailable exactly once."""
    size = 128 * 1024 ** 2
    with tempfile.TemporaryDirectory(prefix='storage-memory.', dir=SCRATCH) as name:
        base = Path(name)
        subject = load(helper, base)
        program = ('import mmap, os, sys; f = os.memfd_create("guest"); n = int(sys.argv[1]); '
                   'os.ftruncate(f, n); m = mmap.mmap(f, n); print("ready", flush=True); input(); '
                   '[m.__setitem__(i, 1) for i in range(0, n, 4096)]; print("used", flush=True); input()')
        guest = subprocess.Popen([sys.executable, '-I', '-S', '-c', program, str(size)],
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        try:
            assert guest.stdout.readline() == 'ready\n'
            ticket = {'name': 'x', 'memory': 2 * size,
                      'qemu': [guest.pid, subject.process_start(guest.pid)]}
            meminfo = lambda: int(next(line for line in Path('/proc/meminfo').read_text().splitlines()
                                       if line.startswith('MemAvailable:')).split()[1]) * 1024
            before, left = subject.resident(ticket), meminfo()
            guest.stdin.write('\n')
            guest.stdin.flush()
            assert guest.stdout.readline() == 'used\n'
            taken, gone = subject.resident(ticket) - before, left - meminfo()
            tolerance = size // 5
            assert abs(taken - size) < tolerance, taken
            assert abs(gone - taken) < tolerance, (gone, taken)
            assert subject.unclaimed(ticket, {'x': 0}) == 2 * size
            assert subject.unclaimed(ticket, {'x': 3 * size}) == 0
            ticket['qemu'][1] += 1
            assert subject.resident(ticket) == 0, 'another process was counted as the guest'
            # The second machine of a launcher counts as well, and what else it has started does not.
            ticket['launcher'] = os.getpid()
            assert subject.resident(ticket) == 0
            subject.GUEST_PROGRAM = Path(sys.executable).resolve().name
            assert subject.resident(ticket) >= taken
        finally:
            guest.kill()
            guest.wait(timeout=3)


def launcher_worker(helper, base):
    """Stand in for a launcher: hold a ticket and leave three children behind."""
    subject = load(helper, Path(base))
    path, ticket = open_ticket(subject, label='launcher')
    os.set_inheritable(ticket, True)
    python = [sys.executable, '-B', '-I', '-S']
    bound = subprocess.Popen([*python, helper, 'bound', '--parent', str(os.getpid()),
                              '--command', '/usr/bin/sleep', '60'], close_fds=False)
    foreground = subprocess.Popen(['/usr/bin/sleep', '60'], close_fds=False)
    monitor = subprocess.Popen([*python, __file__, '--worker', helper, base, 'owner-killed'],
                               close_fds=False, env={'FIXTURE_TICKET': str(path)})
    assert wait_for(Path(base) / 'ready', monitor), 'the monitor did not start'
    while Path(f'/proc/{bound.pid}/comm').read_text() != 'sleep\n':
        time.sleep(0.01)
    publish(Path(base) / 'children', {'pids': [bound.pid, foreground.pid, monitor.pid],
                                      'ticket': str(path)})
    signal.pause()


def run_launcher_case(helper):
    with tempfile.TemporaryDirectory(prefix='storage-launcher.', dir=SCRATCH) as name:
        base = Path(name)
        for child in ('run', 'workspace'):
            (base / child).mkdir(mode=0o700)
        # Another run overlaps, and nothing of it may be touched.
        other = open_ticket(load(helper, base), label='other')[1]
        os.set_inheritable(other, True)
        bystander = subprocess.Popen(['/usr/bin/sleep', '60'], close_fds=False)
        os.set_inheritable(other, False)
        launcher = subprocess.Popen([sys.executable, '-B', '-I', '-S', __file__,
                                     '--launcher', helper, name], stderr=subprocess.DEVNULL)
        try:
            assert wait_for(base / 'children', launcher), 'the launcher did not start'
            record = json.loads((base / 'children').read_bytes())
            children = [os.pidfd_open(pid) for pid in record['pids']]
            launcher.kill()
            launcher.wait(timeout=3)
            for child in children:
                assert select.select([child], [], [], 5)[0], 'a child outlived its launcher'
                os.close(child)
            # Nothing holds the ticket any more, and the monitor saw it through to the end.
            ticket = os.open(record['ticket'], os.O_RDONLY)
            fcntl.flock(ticket, fcntl.LOCK_EX | fcntl.LOCK_NB)
            os.close(ticket)
            assert json.loads((base / 'receipt').read_bytes())['reason'] == 'harness-owner-exited'
            assert bystander.poll() is None, 'the monitor killed a process of another run'
        finally:
            bystander.kill()
            bystander.wait(timeout=3)
            os.close(other)


def run_recovery_cases(helper):
    with tempfile.TemporaryDirectory(prefix='storage-recovery.', dir=SCRATCH) as name:
        base = Path(name)
        subject = load(helper, base)
        subject.WORKSPACE_ROOT = base / 'workspaces'
        subject.WORKSPACE_ROOT.mkdir(mode=0o700)
        subject.HEAVY_SLOT.touch(mode=0o600)
        root = os.open(subject.WORKSPACE_ROOT, os.O_RDONLY | os.O_DIRECTORY)

        def reserve(path):
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                subject.reserve(SimpleNamespace(memory_mib=2048, storage_profile='ledger-token-count',
                                                ticket=str(path), root_fd=root))
            workspace, identity, seconds = output.getvalue().splitlines()
            workspace, metadata = Path(workspace), Path(workspace).lstat()
            assert workspace.parent == subject.WORKSPACE_ROOT and metadata.st_mode & 0o7777 == 0o700
            assert workspace.name.partition('.')[2] == path.name.partition('.')[2]
            assert identity == f'{metadata.st_dev}:{metadata.st_ino}' and seconds == '308'
            return workspace

        (first, held_first), (second, held_second) = (open_ticket(subject, label=l) for l in 'ab')
        dead, live = reserve(first), reserve(second)
        (dead / 'overlay.qcow2').write_bytes(b'x' * 8192)
        (dead / 'nested').mkdir(mode=0o700)
        with contextlib.redirect_stdout(io.StringIO()):
            subject.reconcile()
        assert dead.exists() and live.exists(), 'recovery deleted a live workspace'
        # Closing the last descriptor is what a killed run or a reboot does to the lock.
        os.close(held_first)
        third, held_third = open_ticket(subject, label='c')
        assert 'an earlier workspace remains' in refused(reserve, third)
        (subject.WORKSPACE_ROOT / 'evidence').mkdir(mode=0o700)
        assert 'not workspaces' in refused(subject.reconcile)
        (subject.WORKSPACE_ROOT / 'evidence').rmdir()
        assert (dead / 'overlay.qcow2').exists(), 'a refused recovery deleted a workspace'
        old = subject.WORKSPACE_ROOT / 'run.old_name'
        old.mkdir(mode=0o700)
        slot = os.open(subject.HEAVY_SLOT, os.O_RDONLY)
        fcntl.flock(slot, fcntl.LOCK_EX)
        assert 'outside the queue holds' in refused(subject.reconcile)
        os.close(slot)
        with contextlib.redirect_stdout(io.StringIO()):
            subject.reconcile()
        assert not dead.exists() and not old.exists() and live.exists()
        stuck = os.open(subject.QUEUE_ROOT, os.O_RDONLY)
        fcntl.flock(stuck, fcntl.LOCK_EX)
        subject.LOCK_SECONDS = subject.FIT_SECONDS = 0.2
        try:
            reserve(third)
        except subject.NotAdmitted as refusal:
            assert refusal.status == 75 and 'has held the lock' in str(refusal)
        else:
            raise AssertionError('a start step ignored the queue lock')
        os.close(stuck)
        # Somebody else uses the memory when the run is about to start, and returns it.
        (base / 'available').write_text(str(subject.HEADROOM))
        assert 'RAM requires' in refused(reserve, third)
        subject.FIT_SECONDS = 5
        (base / 'more').write_text(str(64 * subject.GIB))
        returned = threading.Timer(0.5, os.replace, (base / 'more', base / 'available'))
        returned.start()
        reserve(third).rmdir()
        returned.join()
        for descriptor in (held_second, held_third, root):
            os.close(descriptor)


def main():
    if os.geteuid() != 4000 or os.getegid() != 4000:
        raise SystemExit('storage-watch fixture requires verifier guest principal 4000')
    if len(sys.argv) == 5 and sys.argv[1] == '--worker':
        worker(*sys.argv[2:])
        return
    if len(sys.argv) == 5 and sys.argv[1] == '--supervise':
        supervisor_worker(*sys.argv[2:])
        return
    if len(sys.argv) == 6 and sys.argv[1] == '--shortage':
        shortage_worker(*sys.argv[2:])
        return
    if len(sys.argv) == 7 and sys.argv[1] == '--queued':
        queued_run(*sys.argv[2:])
        return
    if len(sys.argv) == 4 and sys.argv[1] == '--launcher':
        launcher_worker(*sys.argv[2:])
        return
    if len(sys.argv) == 4 and sys.argv[1] == '--qmp-child':
        qmp_child(*sys.argv[2:])
        return
    if len(sys.argv) != 2:
        raise SystemExit('expected one production storage helper')
    results = [run_case(sys.argv[1], case)
               for case in ('socket', 'regular', 'permission', 'headroom', 'storage-headroom',
                            'older-yields', 'stuck-queue', 'result-budget', 'diagnostic-budget',
                            'workspace-permission', 'workspace-retired')]
    for result in results:
        print('VM_TRANSIENT_WATCH_CASE=' + json.dumps(result, sort_keys=True), flush=True)
    if not all(result['passed'] for result in results):
        raise SystemExit('production storage watch regression failed')
    print('VM_TRANSIENT_WATCH=pass cases=11 disappeared=3 refusals=7 older_yields=1 stuck_queue=1 filesystem=native '
          'schedule=controlled memory=fixed qemu=not-started children=joined')
    run_accounting_case(sys.argv[1])
    print('VM_TRANSIENT_ACCOUNTING=pass guest_memory=native-memfd counted=once stranger=ignored')
    run_shortage_cases(sys.argv[1])
    print('VM_TRANSIENT_SHORTAGE=pass runs=4 dip=tolerated stopped=fewest-youngest-first hung=next')
    run_queue_cases(sys.argv[1])
    print('VM_TRANSIENT_QUEUE=pass overlap=4 fifth=waits memory=reserved order=arrival pass=bounded '
          'unfit=not-blocking dip=tolerated stopped=not-blocking old=limit-2 alone=writer,timing,batched outside=exclusive expired=75 caller_held=2')
    run_queue_kill_cases(sys.argv[1])
    print('VM_TRANSIENT_QUEUE_KILLS=pass waiting=left admitting=unlocked running=reserved-until-last-process')
    run_recovery_cases(sys.argv[1])
    print('VM_TRANSIENT_RECOVERY=pass reserve=named retained=refused live=kept foreign=refused '
          'outside=refused stuck_queue=75 reconciled=removed readmission=pass')
    results = [run_supervisor_case(sys.argv[1], case)
               for case in ('normal', 'graceful', 'stubborn')]
    for result in results:
        print('VM_TRANSIENT_SUPERVISOR_CASE=' + json.dumps(result, sort_keys=True), flush=True)
    if not all(result['passed'] for result in results):
        raise SystemExit('production storage supervisor cancellation regression failed')
    print('VM_TRANSIENT_SUPERVISOR=pass cases=3 normal=joined graceful=joined stubborn=killed-joined '
          'signals=pidfd qmp=fixture qemu=not-started')
    results = [run_supervisor_case(sys.argv[1], case)
               for case in ('supervisor-killed', 'monitor-killed')]
    for result in results:
        print('VM_TRANSIENT_LIFETIME_CASE=' + json.dumps(result, sort_keys=True), flush=True)
    if not all(result['passed'] for result in results):
        raise SystemExit('a VM process outlived its supervisor or monitor')
    run_launcher_case(sys.argv[1])
    print('VM_TRANSIENT_LIFETIME=pass supervisor=killed monitor=killed launcher=killed orphans=none')
    results = [run_supervisor_case(sys.argv[1], case)
               for case in ('startup-greeting', 'startup-response')]
    for result in results:
        print('VM_TRANSIENT_STARTUP_CASE=' + json.dumps(result, sort_keys=True), flush=True)
    if not all(result['passed'] for result in results):
        raise SystemExit('production storage supervisor startup cancellation regression failed')
    print('VM_TRANSIENT_STARTUP=pass cases=2 greeting=killed-joined response=killed-joined '
          'admission=not-reached qmp=fixture qemu=not-started')
    results = [run_early_supervisor_case(sys.argv[1], case)
               for case in ('startup-launch', 'startup-install')]
    for result in results:
        print('VM_TRANSIENT_EARLY_STARTUP_CASE=' + json.dumps(result, sort_keys=True), flush=True)
    if not all(result['passed'] for result in results):
        raise SystemExit('production storage supervisor early startup regression failed')
    print('VM_TRANSIENT_EARLY_STARTUP=pass cases=2 launch-cancel=joined '
          'install-failure=no-child handlers=restored qmp=fixture qemu=not-started')


if __name__ == '__main__':
    main()
