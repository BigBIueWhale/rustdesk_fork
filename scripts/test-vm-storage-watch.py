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
import select
import signal
import socket
import subprocess
import sys
import tempfile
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
    subject.available_memory = lambda: 64 * subject.GIB
    subject.available_storage = lambda descriptor: 128 * subject.GIB
    # The fixture itself takes the place of the deadline process.
    subject.deadline_owner = os.getppid
    return subject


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
            stop=str(run / 'stop'), receipt=str(base / 'receipt'), results=str(base / 'results')))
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
            if scenario in ('socket', 'regular', 'workspace-permission', 'workspace-retired'):
                second_sample = wait_for(base / 'second-sample', child)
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
            else:
                permission = scenario in ('permission', 'workspace-permission')
                expected = ('PermissionError:' if permission else
                            'memory-headroom' if scenario == 'headroom' else scenario)
                passed = (ready and child.returncode != 0 and terms == [signal.SIGTERM]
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


def slot_worker(helper, base, seconds):
    subject = load(helper, Path(base))
    subject.HEAVY_SLOT = Path(base) / 'slot'
    subject.SLOT_WAIT_SECONDS = int(seconds)
    slot = os.open(subject.HEAVY_SLOT, os.O_RDONLY)
    try:
        subject.hold(slot, subject.HEAVY_SLOT, '', subject.wait_for_slot)
    except subject.NotAdmitted as refusal:
        print(refusal.status, refusal)
    else:
        print('admitted')


def run_lock_cases(helper):
    with tempfile.TemporaryDirectory(prefix='storage-lock.', dir=SCRATCH) as name:
        base = Path(name)
        hold = load(helper, base).hold
        slot = base / 'slot'
        slot.touch(mode=0o600)

        def request(seconds):
            began = time.monotonic()
            result = subprocess.run([sys.executable, '-B', '-I', '-S', __file__, '--slot', helper,
                                     name, str(seconds)], stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL, text=True, check=True, timeout=10)
            return result.stdout.strip(), time.monotonic() - began

        first, second = (os.open(slot, os.O_RDONLY) for _ in range(2))
        # As in the launcher, a short-lived helper locks the descriptor it inherited.
        subprocess.run([sys.executable, '-B', '-I', '-S', '-c',
                        'import runpy, sys; runpy.run_path(sys.argv[1])["hold"]'
                        '(int(sys.argv[2]), sys.argv[3], "busy")', helper, str(first), str(slot)],
                       pass_fds=(first,), check=True, timeout=5)
        assert refused(hold, second, slot, 'busy') == 'busy', 'the lock ended with its helper'
        # This fixture holds the slot and calls the requester, which must not wait for it.
        answer, elapsed = request(60)
        assert answer.startswith('2 VM refused: a caller of this command holds'), answer
        assert elapsed < 5, elapsed
        os.close(first)
        for hold_seconds, wait_seconds, expected in ((1, 30, 'admitted'), (4, 1, '75 VM refused:')):
            holder = subprocess.Popen(['/usr/bin/flock', str(slot), '/usr/bin/sleep', str(hold_seconds)])
            while not refused(hold, second, slot, 'busy'):
                # Taken too early: give the slot back until the other job has it.
                fcntl.flock(second, fcntl.LOCK_UN)
                time.sleep(0.02)
            answer, _ = request(wait_seconds)
            assert answer.startswith(expected), answer
            holder.wait(timeout=10)
        assert not refused(hold, second, slot, 'busy'), 'a released lock was refused'
        (base / 'other').touch(mode=0o600)
        os.replace(base / 'other', slot)
        assert 'is not the file that was locked' in refused(hold, second, slot, 'busy')
        os.close(second)


def launcher_worker(helper, base):
    """Stand in for a launcher: lock the workspace root and leave three children behind."""
    root = os.open(base, os.O_RDONLY | os.O_DIRECTORY)
    fcntl.flock(root, fcntl.LOCK_EX)
    os.set_inheritable(root, True)
    python = [sys.executable, '-B', '-I', '-S']
    bound = subprocess.Popen([*python, helper, 'bound', '--parent', str(os.getpid()),
                              '--command', '/usr/bin/sleep', '60'], close_fds=False)
    foreground = subprocess.Popen(['/usr/bin/sleep', '60'], close_fds=False)
    monitor = subprocess.Popen([*python, __file__, '--worker', helper, base, 'owner-killed'],
                               close_fds=False)
    assert wait_for(Path(base) / 'ready', monitor), 'the monitor did not start'
    while Path(f'/proc/{bound.pid}/comm').read_text() != 'sleep\n':
        time.sleep(0.01)
    publish(Path(base) / 'children', [bound.pid, foreground.pid, monitor.pid])
    signal.pause()


def run_launcher_case(helper):
    with tempfile.TemporaryDirectory(prefix='storage-launcher.', dir=SCRATCH) as name:
        base = Path(name)
        for child in ('run', 'workspace'):
            (base / child).mkdir(mode=0o700)
        launcher = subprocess.Popen([sys.executable, '-B', '-I', '-S', __file__,
                                     '--launcher', helper, name], stderr=subprocess.DEVNULL)
        assert wait_for(base / 'children', launcher), 'the launcher did not start'
        children = [os.pidfd_open(pid) for pid in json.loads((base / 'children').read_bytes())]
        launcher.kill()
        launcher.wait(timeout=3)
        for child in children:
            assert select.select([child], [], [], 5)[0], 'a child outlived its launcher'
            os.close(child)
        # Nothing holds the lock any more, and the monitor saw it through to the end.
        root = os.open(base, os.O_RDONLY | os.O_DIRECTORY)
        fcntl.flock(root, fcntl.LOCK_EX | fcntl.LOCK_NB)
        os.close(root)
        assert json.loads((base / 'receipt').read_bytes())['reason'] == 'harness-owner-exited'


def run_recovery_cases(helper):
    with tempfile.TemporaryDirectory(prefix='storage-recovery.', dir=SCRATCH) as name:
        base = Path(name)
        subject = load(helper, base)

        def reserve(root):
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                subject.reserve(2048, 'ledger-token-count', root)
            path, identity, seconds = output.getvalue().splitlines()
            assert seconds == '8', 'the deadline allowance differs'
            metadata = Path(path).lstat()
            assert Path(path).parent == base and metadata.st_mode & 0o7777 == 0o700
            assert identity == f'{metadata.st_dev}:{metadata.st_ino}'
            return Path(path)

        live = os.open(base, os.O_RDONLY | os.O_DIRECTORY)
        workspace = reserve(live)
        (workspace / 'overlay.qcow2').write_bytes(b'x' * 8192)
        (workspace / 'nested').mkdir(mode=0o700)
        assert 'an earlier workspace remains' in refused(subject.reserve, 2048, 'ledger-token-count', live)
        assert 'a live VM run still owns' in refused(subject.reconcile)
        assert (workspace / 'overlay.qcow2').exists(), 'a refusal changed the live workspace'
        # Closing the last descriptor is what a killed run or a reboot does to the lock.
        os.close(live)
        later = os.open(base, os.O_RDONLY | os.O_DIRECTORY)
        assert 'an earlier workspace remains' in refused(subject.reserve, 2048, 'ledger-token-count', later)
        os.close(later)
        (base / 'evidence').mkdir(mode=0o700)
        assert 'not workspaces' in refused(subject.reconcile)
        assert (workspace / 'overlay.qcow2').exists(), 'a refused recovery deleted a workspace'
        (base / 'evidence').rmdir()
        with contextlib.redirect_stdout(io.StringIO()):
            subject.reconcile()
        assert not os.listdir(base), 'reconciliation left the workspace'
        later = os.open(base, os.O_RDONLY | os.O_DIRECTORY)
        reserve(later).rmdir()
        os.close(later)


def main():
    if os.geteuid() != 4000 or os.getegid() != 4000:
        raise SystemExit('storage-watch fixture requires verifier guest principal 4000')
    if len(sys.argv) == 5 and sys.argv[1] == '--worker':
        worker(*sys.argv[2:])
        return
    if len(sys.argv) == 5 and sys.argv[1] == '--supervise':
        supervisor_worker(*sys.argv[2:])
        return
    if len(sys.argv) == 5 and sys.argv[1] == '--slot':
        slot_worker(*sys.argv[2:])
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
                            'result-budget', 'diagnostic-budget',
                            'workspace-permission', 'workspace-retired')]
    for result in results:
        print('VM_TRANSIENT_WATCH_CASE=' + json.dumps(result, sort_keys=True), flush=True)
    if not all(result['passed'] for result in results):
        raise SystemExit('production storage watch regression failed')
    print('VM_TRANSIENT_WATCH=pass cases=9 disappeared=3 refusals=6 filesystem=native '
          'schedule=controlled memory=fixed qemu=not-started children=joined')
    run_lock_cases(sys.argv[1])
    print('VM_TRANSIENT_LOCKS=pass held=refused caller_held=refused waited=admitted expired=refused '
          'helper_exit=retained release=admitted replaced=refused')
    run_recovery_cases(sys.argv[1])
    print('VM_TRANSIENT_RECOVERY=pass reserve=private retained=refused live=refused foreign=refused '
          'reconciled=removed readmission=pass')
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
