#!/usr/bin/env python3
"""Execute production maintainer scripts with real dpkg in the disposable VM."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time


REPO = Path('/mnt/rustdesk-verifier-inputs/repo')
PACKAGE = 'rustdesk-maintainer-fixture'
UNIT = 'rustdesk.service'
INIT = Path('/etc/init.d/rustdesk')
UNIT_PATH = Path('/usr/lib/systemd/system/rustdesk.service')
BASELINE_SHA = '89a2f108215ea75de2cc61624fd37d46e7f05abf904475e62f56ddf6acd137a9'
RECEIPT = ('DEBIAN_MAINTAINER_NATIVE=pass baseline=disabled-state-lost '
           'candidate=disabled-state-preserved remove-purge=ok deconfigure=ok '
           'tools=actual package=fixture service=oneshot product=unexecuted')
ENV = {'PATH': '/usr/sbin:/usr/bin:/sbin:/bin', 'LC_ALL': 'C', 'HOME': '/root',
       'DEBIAN_FRONTEND': 'noninteractive', 'SYSTEMD_PAGER': '', 'SYSTEMD_COLORS': '0'}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def run(arguments, *, expected=0, maintainer=None):
    environment = dict(ENV)
    if maintainer is not None:
        environment.update(DPKG_MAINTSCRIPT_PACKAGE=PACKAGE,
                           DPKG_MAINTSCRIPT_NAME=maintainer,
                           DPKG_MAINTSCRIPT_ARCH='all')
    process = subprocess.Popen(arguments, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                               env=environment, start_new_session=True)
    try:
        output, _ = process.communicate(timeout=30)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        output, _ = process.communicate()
        raise RuntimeError(f'command timed out and was joined: {arguments!r}: {output[-4096:]!r}')
    require(len(output) <= 65536, f'command diagnostics exceeded bound: {arguments!r}')
    require(process.returncode == expected,
            f'command exit {process.returncode}, expected {expected}: {arguments!r}: {output!r}')
    decoded = output.decode('utf-8', errors='strict')
    print('DEBIAN_MAINTAINER_COMMAND=' + json.dumps({
        'argv': arguments, 'exit': process.returncode, 'maintainer': maintainer,
        'output': decoded}), flush=True)
    return decoded


def links():
    return {str(path): os.readlink(path) for path in Path('/etc').glob('rc?.d/*rustdesk')
            if path.is_symlink()}


def status():
    return run(['dpkg-query', '-W', '-f=${db:Status-Status}', PACKAGE]).strip()


def service_state():
    return run(['systemctl', 'show', '--property=ActiveState', '--value', UNIT]).strip()


def write(path, contents, mode=0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open('xb') as output:
        output.write(contents)
    path.chmod(mode)


def package(work, version, sources, prerm):
    stage = work / version
    write(stage / 'DEBIAN/control', (
        f'Package: {PACKAGE}\nVersion: {version}\nArchitecture: all\n'
        'Maintainer: RustDesk isolated test <nobody@example.invalid>\n'
        'Description: disposable maintainer script fixture\n').encode())
    write(stage / 'DEBIAN/conffiles', b'/etc/init.d/rustdesk\n')
    for name in ('preinst', 'postinst', 'prerm', 'postrm'):
        write(stage / 'DEBIAN' / name, prerm if name == 'prerm' else sources[name], 0o755)
    write(stage / 'etc/init.d/rustdesk', sources['init'], 0o755)
    # The real scripts manage a harmless native systemd unit, not a RustDesk process.
    write(stage / 'usr/lib/systemd/system/rustdesk.service',
          b'[Unit]\nDescription=Disposable maintainer fixture\n'
          b'[Service]\nType=oneshot\nExecStart=/bin/true\nRemainAfterExit=yes\n'
          b'RuntimeDirectory=rustdesk\nRuntimeDirectoryMode=0700\nRuntimeDirectoryPreserve=yes\n'
          b'[Install]\nWantedBy=multi-user.target\n')
    for directory in [stage, *(p for p in stage.rglob('*') if p.is_dir())]:
        directory.chmod(0o755)
    output = work / f'{version}.deb'
    run(['dpkg-deb', '--root-owner-group', '--build', str(stage), str(output)])
    require(output.stat().st_size <= 65536, 'fixture package exceeds bound')
    return output


def removed_and_installed(work, sources):
    """What a removed version up to hardened.6 has left in the settings of root must not become the password of the service.
    A newer one had a password of its own, and after a purge there is nothing. The service runs again each time, unless the
    owner had disabled it: hardened.6 did so itself when it was removed, and deleted a unit of his own."""
    settings = Path('/root/.config/rustdesk')
    mark = settings / 'former_passwords'
    new = package(work, '1.4.7-hardened.8', sources, sources['prerm'])
    former = {'1.4.7': package(work, '1.4.7', sources, (REPO / 'res/DEBIAN/released-prerm').read_bytes()),
              '1.4.7-hardened.7': package(work, '1.4.7-hardened.7', sources, sources['prerm'])}
    own_unit = Path('/etc/systemd/system') / UNIT
    for version, removal, is_disabled, is_marked, has_own_unit in [
            ('1.4.7', '--remove', False, True, False), ('1.4.7', '--remove', True, True, False),
            ('1.4.7', '--remove', False, True, True), ('1.4.7', '--remove', True, True, True),
            ('1.4.7', '--purge', False, False, False),
            ('1.4.7-hardened.7', '--remove', False, False, False), ('1.4.7-hardened.7', '--remove', True, False, False),
            ('1.4.7-hardened.7', '--remove', False, False, True), ('1.4.7-hardened.7', '--remove', True, False, True)]:
        case = f'{removal} of {version}, disabled={is_disabled}, own unit={has_own_unit}'
        require(not settings.exists() and not own_unit.exists(), f'{case}: earlier settings are left')
        if has_own_unit:
            write(own_unit, b'[Service]\nType=oneshot\nExecStart=/bin/true\nRemainAfterExit=yes\n'
                            b'[Install]\nWantedBy=graphical.target\n')
        run(['dpkg', '--install', str(former[version])])
        require(service_state() == 'active', f'{case}: the former version does not run')
        write(settings / 'RustDesk.toml', b"password_prs = '01'\n", 0o600)
        if is_disabled:
            run(['systemctl', 'disable', '--now', UNIT])
        run(['dpkg', removal, PACKAGE])
        run(['dpkg', '--install', str(new)])
        require(mark.exists() == is_marked, f'{case}: the mark is {"absent" if is_marked else "there"}')
        require(not is_marked or mark.stat().st_size > 1, f'{case}: the mark does not tell one end from the next')
        require(service_state() == ('inactive' if is_disabled else 'active'), f'{case}: the service is {service_state()}')
        run(['dpkg', '--purge', PACKAGE])
        own_unit.unlink(missing_ok=True)
        run(['systemctl', 'daemon-reload'])


def refusals(work, sources, candidate):
    """A held supervisor lease blocks removal and upgrade, and an older version never replaces a newer one."""
    def version():
        return run(['dpkg-query', '-W', '-f=${Version}', PACKAGE]).strip()

    def refuse(arguments, message, expected_version, case, service='active'):
        output = run(arguments, expected=1)
        require(message in output, f'{case}: refusal does not explain itself')
        require(status() == 'installed' and version() == expected_version and service_state() == service,
                f'{case}: refusal did not leave the package installed and its unit {service}')
        cases.append(case)

    def process_unit(preserve):
        write(drop, b'[Service]\nType=simple\nRemainAfterExit=no\nExecStart=\n'
                    b'ExecStart=/bin/sleep infinity\nRuntimeDirectoryPreserve=' + preserve + b'\n')
        run(['systemctl', 'daemon-reload'])
        run(['systemctl', 'restart', UNIT])

    def original_unit():
        drop.unlink()
        drop.parent.rmdir()
        run(['systemctl', 'daemon-reload'])
        run(['systemctl', 'restart', UNIT])

    cases = []
    newer = package(work, '3.0', sources, sources['prerm'])
    lease = Path('/run/rustdesk/service-supervisor.lock')
    drop = Path('/etc/systemd/system/rustdesk.service.d/process.conf')
    remove = ['dpkg', '--remove', PACKAGE]
    run(['dpkg', '--install', str(candidate)])
    require(service_state() == 'active' and lease.parent.is_dir(), 'refusal fixture service is not active')

    # This process stands in for a supervisor under another service manager. The unit has no process, so
    # stopping it would do nothing but delete the lease.
    with lease.open('xb') as held:
        fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
        refuse(remove, 'service is still running', '2.0', 'remove-while-held')
        refuse(['dpkg', '--install', str(newer)], 'service is still running', '2.0', 'upgrade-while-held')
        require(lease.exists(), 'package scripts deleted the lease of another supervisor')

    # A unit with a process is stopped before the test. The lease must survive that, or a second attempt
    # would find only the lease of the unit that the first one started again.
    process_unit(b'yes')
    with lease.open('r+b') as held:
        fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
        identity = lease.stat().st_ino
        for attempt in ('first', 'second'):
            refuse(remove, 'service is still running', '2.0', f'remove-after-stop-{attempt}', 'inactive')
            require(lease.stat().st_ino == identity, 'stopping the unit replaced the lease')
    original_unit()

    # An administrator's unit may still let systemd delete the folder. The open descriptor covers the stop.
    process_unit(b'no')
    with lease.open('xb') as held:
        fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
        refuse(remove, 'service is still running', '2.0', 'remove-while-held-and-deleted')
        require(not lease.exists(), 'fixture did not make systemd delete the lease')
    original_unit()

    run(['dpkg', '--install', str(newer)])
    require(version() == '3.0' and service_state() == 'active', 'upgrade without a held lease failed')
    refuse(['dpkg', '--install', str(candidate)], 'refusing to downgrade 3.0 to 2.0', '3.0', 'downgrade')
    run(remove)
    require(status() == 'config-files' and service_state() == 'inactive', 'removal without a held lease failed')
    require(lease.parent.is_dir(), 'removal deleted the runtime directory')
    run(['dpkg', '--purge', PACKAGE])
    require(not INIT.exists() and not links() and not lease.parent.exists(),
            'purge after the refusals left package state')
    print('DEBIAN_MAINTAINER_REFUSALS=' + json.dumps({'refused': cases, 'then': [
        'upgrade', 'remove', 'purge']}), flush=True)


# What the unit set until 2026-12-22.
FORMER_LIMITS = '''CapabilityBoundingSet=~CAP_SYS_MODULE CAP_SYS_BOOT CAP_SYS_RAWIO CAP_NET_ADMIN
RestrictAddressFamilies=AF_UNIX AF_INET
ProtectKernelModules=yes
ProtectKernelTunables=yes
RestrictRealtime=yes
LockPersonality=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service mount umount umount2 pidfd_open pidfd_send_signal renameat2
'''
OWNER = 4005
AS_OWNER = ['/usr/bin/setpriv', f'--reuid={OWNER}', f'--regid={OWNER}', '--clear-groups']


def inside_unit(label):
    """In the place of the service: root and the account of the desktop each mount a file system."""
    result = dict(line.split(':\t', 1) for line in Path('/proc/self/status').read_text().splitlines()
                  if line.startswith(('Seccomp:', 'NoNewPrivs:')))
    for who, prefix in (('root', []), ('owner', [*AS_OWNER, '/usr/bin/sudo', '-n'])):
        place = Path(f'/mnt/unit-{label}-{who}')
        done = subprocess.run([*prefix, '/usr/bin/mount', '-t', 'tmpfs', '-o', 'mode=755', 'unit', str(place)],
                              env=ENV, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=20)
        if done.returncode == 0:
            (place / 'pasted.txt').write_text('pasted\n')
        result[who] = {'mount_exit': done.returncode, 'error': done.stderr[-300:],
                       'inside': (place / 'pasted.txt').exists()}
    report = Path(f'/run/unit-{label}.json')
    report.with_suffix('.new').write_text(json.dumps(result))
    report.with_suffix('.new').rename(report)
    time.sleep(60)


def unit_mounts():
    """A file that the server child mounts has to reach the file manager. The former unit hid it."""
    source = (REPO / 'res/rustdesk.service').read_text()
    sudoers = Path('/etc/sudoers.d/rustdesk-unit-owner')
    require(shutil.which('sudo', path=ENV['PATH']) is not None and not sudoers.exists(), 'requires sudo')
    run(['useradd', '--uid', str(OWNER), '--user-group', '--create-home', 'rdunitowner'])
    write(sudoers, b'rdunitowner ALL=(ALL) NOPASSWD: ALL\n', 0o440)
    observed = {}
    try:
        for label, limits in (('former', FORMER_LIMITS), ('shipped', '')):
            unit = Path(f'/run/systemd/system/rustdesk-unit-{label}.service')
            text = source.replace('Type=notify\nNotifyAccess=main\n', 'Type=exec\n').replace(
                'ExecStart=/usr/bin/rustdesk --service\n',
                f'ExecStart=/usr/bin/python3 -B -I -S {Path(__file__)} --inside-unit {label}\n')
            require(text.count('--inside-unit') == 1 and 'Type=notify' not in text, 'the shipped unit differs')
            write(unit, text.replace('[Install]\n', limits + '\n[Install]\n').encode())
            places = [Path(f'/mnt/unit-{label}-{who}') for who in ('root', 'owner')]
            for place in places:
                place.mkdir()
            report = Path(f'/run/unit-{label}.json')
            try:
                run(['systemctl', 'daemon-reload'])
                run(['systemctl', 'start', unit.name])
                deadline = time.monotonic() + 30
                while not report.exists() and time.monotonic() < deadline:
                    time.sleep(0.1)
                require(report.exists(), f'the {label} unit gave no report')
                observed[label] = json.loads(report.read_text())
                for who, place in zip(('root', 'owner'), places):
                    seen = subprocess.run([*AS_OWNER, '/usr/bin/cat', str(place / 'pasted.txt')], env=ENV,
                                          capture_output=True, text=True, timeout=10)
                    observed[label][who]['desktop'] = seen.returncode == 0 and seen.stdout == 'pasted\n'
            finally:
                run(['systemctl', 'stop', unit.name])
                for place in places:
                    if os.path.ismount(place):
                        run(['umount', str(place)])
                    place.rmdir()
                unit.unlink()
                report.unlink(missing_ok=True)
                run(['systemctl', 'daemon-reload'])
    finally:
        sudoers.unlink()
        run(['userdel', '--remove', 'rdunitowner'])
    print('DEBIAN_UNIT_MOUNT_OBSERVED=' + json.dumps(observed, sort_keys=True), flush=True)
    former, shipped = observed['former'], observed['shipped']
    require(former['root']['inside'] and not former['root']['desktop'], 'the former unit did not hide the file')
    require(all(shipped[who]['inside'] and shipped[who]['desktop'] for who in ('root', 'owner'))
            and shipped['Seccomp'].strip() == shipped['NoNewPrivs'].strip() == '0',
            'the shipped unit hides what its processes mount, or limits them')
    print('DEBIAN_UNIT_MOUNT_NATIVE=pass former=hidden shipped=visible sudo=root systemd=actual', flush=True)


# In place of RustDesk: it keeps the lease and the shell of the owner's terminal, as the supervisor and its server
# child do. When it ends, the terminal hangs up.
SUPERVISOR = '''import fcntl, os, pty, select, signal, subprocess, sys, time
os.makedirs('/run/rustdesk', exist_ok=True)
lease = open('/run/rustdesk/service-supervisor.lock', 'w')
fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
work, version = '/run/update-fixture/', sys.argv[1]
def end(*_):
    if master is not None:
        os.kill(shell, signal.SIGHUP)
        os.close(master)
    os._exit(0)
master = None
signal.signal(signal.SIGTERM, end)
with open(work + 'version.new', 'w') as output:
    output.write(version)
os.rename(work + 'version.new', work + 'version')
way_back = '/usr/lib/rustdesk-fork/way-back'
if os.path.exists(way_back):
    subprocess.run([way_back, 'passed'])
while True:
    if os.path.exists(work + 'type'):
        with open(work + 'type') as stream:
            line = stream.read()
        os.unlink(work + 'type')
        if line == 'hang up':
            os.kill(shell, signal.SIGHUP)
            os.close(master)
            os.waitpid(shell, 0)
            master = None
            continue
        if master is None:
            shell, master = pty.fork()
        if shell == 0:
            os.execv('/usr/bin/setpriv', ['setpriv', '--reuid=4005', '--regid=4005', '--clear-groups',
                                          '--reset-env', '/bin/bash', '--norc', '-i'])
        os.write(master, line.encode() + b'\\n')
    if master is not None and select.select([master], [], [], 0.05)[0]:
        try:
            shown = os.read(master, 65536)
        except OSError:
            os.close(master)
            os.waitpid(shell, 0)
            master = None
            continue
        with open(work + 'screen', 'ab') as screen:
            screen.write(shown)
    else:
        time.sleep(0.05)
'''


# In place of a service that tries itself: it calls the way back when the test says so.
TRIAL = '''import os, subprocess, sys, time
work = '/run/update-fixture/'
with open(work + 'version.new', 'w') as output:
    output.write(sys.argv[1])
os.rename(work + 'version.new', work + 'version')
while True:
    if os.path.exists(work + 'call'):
        with open(work + 'call') as stream:
            words = stream.read().split('|')
        os.unlink(work + 'call')
        code = subprocess.run(['/usr/lib/rustdesk-fork/way-back', *words]).returncode
        with open(work + 'said.new', 'w') as output:
            output.write(str(code))
        os.rename(work + 'said.new', work + 'said')
        if words[0] == 'back' and code == 0:
            sys.exit(1)
    time.sleep(0.05)
'''


def way_back_script():
    """The script of the package, which knows the package by its name."""
    script = (REPO / 'res/way-back').read_text()
    for call in ("${db:Status-Status}' rustdesk;", '--configure rustdesk &'):
        require(script.count(call) == 1, f'the way back has no {call!r}')
        script = script.replace(call, call.replace('rustdesk', PACKAGE))
    return script.encode()


def update_package(work, version, scripts, filler=0):
    stage = work / f'update-{version}'
    write(stage / 'DEBIAN/control', (
        f'Package: {PACKAGE}\nVersion: {version}\nArchitecture: all\n'
        'Maintainer: RustDesk isolated test <nobody@example.invalid>\n'
        'Description: disposable update fixture\n').encode())
    write(stage / 'DEBIAN/conffiles', b'/etc/init.d/rustdesk\n')
    for name in ('preinst', 'postinst', 'prerm', 'postrm'):
        write(stage / 'DEBIAN' / name, scripts[name], 0o755)
    write(stage / 'etc/init.d/rustdesk', scripts['init'], 0o755)
    write(stage / scripts['unit-path'], scripts['unit'].decode().replace(
        'Type=notify\nNotifyAccess=main\n', 'Type=exec\n').replace(
        'ExecStart=/usr/bin/rustdesk --service\n',
        f'ExecStart=/usr/share/rustdesk/rustdesk -B -I -S /usr/share/rustdesk/supervisor.py {version}\n').encode())
    # The package scripts compare this program with the running one.
    write(stage / 'usr/share/rustdesk/rustdesk', Path('/usr/bin/python3').read_bytes(), 0o755)
    write(stage / 'usr/share/rustdesk/supervisor.py', scripts.get('program', SUPERVISOR).encode())
    if 'way-back' in scripts:
        write(stage / 'usr/lib/rustdesk-fork/way-back', scripts['way-back'], 0o755)
    # Enough to write that dpkg is still at work when the test ends it.
    write(stage / 'usr/share/rustdesk/filler', b'')
    with (stage / 'usr/share/rustdesk/filler').open('wb') as output:
        for _ in range(filler):
            output.write(os.urandom(1024 * 1024))
    for directory in [stage, *(p for p in stage.rglob('*') if p.is_dir())]:
        directory.chmod(0o755)
    output = work / f'update-{version}.deb'
    run(['dpkg-deb', '--root-owner-group', '-Znone', '--build', str(stage), str(output)])
    shutil.rmtree(stage)
    output.chmod(0o644)
    return output


def updates(sources, released):
    """An update that the owner starts in the RustDesk terminal ends with the service up, whatever dies on the way."""
    sources = {**sources, 'unit': (REPO / 'res/rustdesk.service').read_bytes(), 'way-back': way_back_script(),
               'unit-path': 'usr/lib/systemd/system/rustdesk.service'}
    # hardened.6 copied its unit into place when it was configured.
    released = {**sources, **released, 'unit-path': 'usr/share/rustdesk/files/systemd/rustdesk.service'}
    released.pop('way-back')
    fixture = Path('/run/update-fixture')
    sudoers = Path('/etc/sudoers.d/rustdesk-unit-owner')
    # The disk of the VM may grow by 1 GiB only, so the archives are kept in memory.
    work = Path('/dev/shm/update-fixture')
    for directory in (work, fixture):
        directory.mkdir(mode=0o755)
        directory.chmod(0o755)
    run(['useradd', '--uid', str(OWNER), '--user-group', '--create-home', 'rdunitowner'])
    write(sudoers, b'rdunitowner ALL=(ALL) NOPASSWD: ALL\n', 0o440)
    observed = {}

    def ask(*arguments):
        return subprocess.run(arguments, env=ENV, capture_output=True, text=True, timeout=10).stdout.strip()

    def pid():
        return ask('systemctl', 'show', '--property=MainPID', '--value', UNIT)

    def is_active():
        return ask('systemctl', 'show', '--property=ActiveState', '--value', UNIT) == 'active'

    def running():
        """The version that the service runs now, or nothing."""
        version = fixture / 'version'
        # The unit of hardened.6 is active before its program has written anything.
        return version.read_text() if is_active() and pid() != '0' and version.exists() else None

    def package_state():
        return ask('dpkg-query', '-W', '-f=${db:Status-Status} ${Version}', PACKAGE)

    def type_line(line):
        (fixture / 'type.new').write_text(line)
        (fixture / 'type.new').rename(fixture / 'type')

    def eventually(condition, seconds, message, pause=0.2):
        deadline = time.monotonic() + seconds
        while not condition():
            if time.monotonic() >= deadline:
                screen = (fixture / 'screen').read_bytes()[-3000:] if (fixture / 'screen').exists() else b''
                raise RuntimeError(f'{message}: service={running()} package={package_state()} screen={screen!r}')
            time.sleep(pause)

    def observers():
        return ask('systemctl', 'list-units', '--all', '--plain', '--no-legend', 'rustdesk-update-*')

    def dpkg_at_work():
        for proc in Path('/proc').iterdir():
            if proc.name.isdigit():
                try:
                    arguments = (proc / 'cmdline').read_bytes().split(b'\0')
                except OSError:
                    continue
                if arguments[0] == b'dpkg' and b'--install' in arguments:
                    return int(proc.name)
        return None

    def updated(case, version, seconds=60):
        eventually(lambda: running() == version and package_state() == f'installed {version}' and not observers(),
                   seconds, f'{case} did not end with version {version}')
        observed[case] = {'service': version, 'package': package_state()}

    def unpacking():
        """The large file that dpkg is writing. One that died leaves its file behind."""
        try:
            info = Path('/usr/share/rustdesk/filler.dpkg-new').stat()
        except FileNotFoundError:
            return None
        return info.st_ino, info.st_ctime_ns

    def interrupted(case, archive, interrupt):
        """Something dies while dpkg unpacks."""
        left = unpacking()
        type_line(f'sudo dpkg --install {archive}')
        eventually(lambda: unpacking() not in (None, left), 30, f'{case}: dpkg did not unpack', pause=0.005)
        require(dpkg_at_work() is not None, f'{case}: dpkg had ended already')
        interrupt()
        eventually(lambda: dpkg_at_work() is None and not observers(), 60, f'{case}: dpkg or its observer remained')
        observed[case] = {'service': running(), 'package': package_state()}

    def owner_shells():
        return ask('pgrep', '--uid', str(OWNER), '--exact', 'bash')

    try:
        # The updates of the tests before have observers too, and one of them would start the service here.
        eventually(lambda: not observers(), 90, 'an observer of an earlier test remained')
        # The scripts and the unit of hardened.6 stop the service, and dpkg with it, before anything is replaced.
        # DEPLOYMENT.md names the command that works there.
        first, second = update_package(work, '1.0', released), update_package(work, '2.0', sources)
        run(['dpkg', '--install', str(first)])
        eventually(lambda: running() == '1.0', 20, 'hardened.6 does not run')
        type_line(f'sudo systemd-run --collect apt-get install --yes {second}')
        updated('hardened.6 outside of the terminal', '2.0')
        run(['dpkg', '--purge', PACKAGE])
        run(['dpkg', '--install', str(first)])
        eventually(lambda: running() == '1.0', 20, 'hardened.6 does not run again')
        type_line(f'sudo dpkg --install {second}')
        eventually(lambda: not is_active(), 30, 'hardened.6 did not stop its service')
        time.sleep(15)
        observed['hardened.6 in the terminal'] = {'service': running(), 'package': package_state()}
        require(running() is None, 'an update of hardened.6 in its terminal does not end with the service down')
        run(['dpkg', '--install', str(second)])
        updated('hardened.6 repeated', '2.0')

        type_line(f"sudo dpkg --install {update_package(work, '2.1', sources)}")
        updated('dpkg', '2.1')
        type_line(f"sudo apt-get install --yes {update_package(work, '2.2', sources)}")
        updated('apt', '2.2')
        type_line(f"sudo dpkg --unpack {update_package(work, '2.3', sources)}")
        updated('dpkg that ended before the configuration', '2.3')

        large = update_package(work, '2.4', sources, filler=100)
        before = pid()
        interrupted('dpkg killed', large, lambda: os.kill(dpkg_at_work(), signal.SIGKILL))
        # Some of its files can be new ones by then, so the version before comes back as a whole.
        require(running() == '2.3' and pid() != before and unpacking() is None,
                'the former version did not come back after dpkg was killed')
        interrupted('connection lost', large, lambda: type_line('hang up'))
        # dpkg may die with the terminal or finish without it.
        require(not owner_shells() and running() == ('2.4' if package_state() == 'installed 2.4' else '2.3'),
                f"the service is not up after the connection was lost: {observed['connection lost']}")
        # dpkg has already repeated the first of the two.
        type_line(f'sudo apt-get install --yes --reinstall {large}')
        updated('apt after both', '2.4')

        # A power cut after the new files are in place: nothing of the update is left but the files.
        unpack = subprocess.Popen(['dpkg', '--unpack', str(update_package(work, '2.5', sources, filler=100))],
                                  env=ENV, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        eventually(unpacking, 30, 'dpkg did not unpack before the power cut', pause=0.005)
        run(['systemctl', 'kill', '--signal=KILL', 'rustdesk-update-*'])
        require(unpack.wait(timeout=30) == 0 and not observers(), 'the power cut left more than the files')
        run(['systemctl', 'daemon-reload'])
        run(['systemctl', 'kill', '--signal=KILL', UNIT])
        # It passes its trial and finishes the package.
        updated('power cut', '2.5')
        run(['dpkg', '--purge', PACKAGE])
    except Exception:
        for command in (['tail', '--lines=60', '/var/log/dpkg.log'],
                        ['journalctl', '--no-pager', '--lines=60', '--output=short-precise',
                         '--unit=rustdesk.service', '--unit=rustdesk-update-*']):
            print('DEBIAN_UPDATE_DIAGNOSTIC=' + json.dumps(ask(*command)[-9000:]), flush=True)
        raise
    finally:
        print('DEBIAN_UPDATE_OBSERVED=' + json.dumps(observed, sort_keys=True), flush=True)
        sudoers.unlink()
        run(['userdel', '--remove', 'rdunitowner'])
        shutil.rmtree(fixture)
        shutil.rmtree(work)
    print('DEBIAN_UPDATE_NATIVE=pass hardened.6=service-down documented-way=ok dpkg=ok apt=ok '
          'unconfigured=finished killed=former-back hangup=service-up power-cut=new-runs programs=actual product=unexecuted', flush=True)


def way_back(sources, released):
    """An update on trial gives its place back, or keeps it for good, and the settings go with the version."""
    sources = {**sources, 'unit': (REPO / 'res/rustdesk.service').read_bytes(), 'program': TRIAL,
               'unit-path': 'usr/lib/systemd/system/rustdesk.service',
               'way-back': way_back_script()}
    released = {**sources, **released, 'unit-path': 'usr/share/rustdesk/files/systemd/rustdesk.service'}
    released.pop('way-back')
    fixture, work = Path('/run/update-fixture'), Path('/dev/shm/update-fixture')
    for directory in (work, fixture):
        directory.mkdir(mode=0o755)
    settings = Path('/root/.config/rustdesk/RustDesk.toml')
    program, former, state = (Path(path) for path in (
        '/usr/share/rustdesk', '/usr/share/rustdesk-former', '/var/lib/rustdesk-former'))
    guard = Path('/etc/systemd/system/rustdesk-update-guard.service')
    done = []

    def ask(*arguments):
        return subprocess.run(arguments, env=ENV, capture_output=True, text=True, timeout=10).stdout.strip()

    def eventually(condition, message):
        deadline = time.monotonic() + 60
        while not condition():
            require(time.monotonic() < deadline, f'{message}: runs {running()}, {ask("journalctl", "-u", UNIT, "-n", "20", "-o", "cat")}')
            time.sleep(0.1)

    def running():
        version = fixture / 'version'
        is_up = ask('systemctl', 'show', '--property=MainPID', '--value', UNIT) != '0'
        return version.read_text() if is_up and version.exists() else None

    def install(version, scripts=sources):
        archive = update_package(work, version, {**scripts, 'program': f'# {version}\n' + scripts['program']})
        run(['dpkg', '--install', str(archive)])
        archive.unlink()
        eventually(lambda: running() == version and not ask(
            'systemctl', 'list-units', '--all', '--plain', '--no-legend', 'rustdesk-update-*'), f'{version} does not run')

    def version_in(folder):
        return (folder / 'supervisor.py').read_text().split('\n', 1)[0][2:]

    def begin_call(*words):
        (fixture / 'said').unlink(missing_ok=True)
        (fixture / 'call.new').write_text('|'.join(words))
        (fixture / 'call.new').rename(fixture / 'call')

    def call(*words):
        begin_call(*words)
        eventually(lambda: (fixture / 'said').exists(), f'{words} got no answer')
        return (fixture / 'said').read_text()

    try:
        install('4.0')
        settings.parent.mkdir(parents=True, exist_ok=True)
        settings.write_text('of 4.0\n')
        install('4.1')
        require(version_in(former) == '4.0' and (state / 'settings/RustDesk.toml').read_text() == 'of 4.0\n',
                'the former version or its settings were not kept')
        settings.write_text('of 4.1, in a new form\n')
        require(call('back', 'nobody can log in') == '0', 'the way back failed')
        eventually(lambda: running() == '4.0', 'the former version does not run again')
        require(version_in(program) == '4.0' and settings.read_text() == 'of 4.0\n'
                and (program / 'failed-update').read_text() == '4.1\n' and not former.exists() and not state.exists(),
                'the former version came back incompletely')
        done.append('back')

        install('4.2')
        began = Path('/run/rustdesk/trial-began')
        require(not (program / 'failed-update').exists() and began.exists(), 'there is no trial')
        with open('/run/rustdesk/way-back.lock', 'w') as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            begin_call('passed')
            eventually(lambda: not began.exists(), 'the trial would go on if the lock is never free')
            require(former.exists() and not (fixture / 'said').exists(), 'the way back did not wait for the lock')
        eventually(lambda: (fixture / 'said').exists(), 'the trial did not end')
        require((fixture / 'said').read_text() == '0', 'the end of the trial failed')
        require(not former.exists() and not state.exists(), 'something of the former version stayed')
        for _ in range(3):
            before = ask('systemctl', 'show', '--property=MainPID', '--value', UNIT)
            run(['systemctl', 'kill', '--signal=KILL', UNIT])
            eventually(lambda: ask('systemctl', 'show', '--property=MainPID', '--value', UNIT) not in ('0', before),
                       'the service did not start again')
        require(version_in(program) == '4.2', 'crashes led back')
        done.append('passed')

        # 4.3 is on trial and still runs when the files of 4.4 are in place. Its failure is none of 4.4.
        install('4.3')
        archive = update_package(work, '4.4', {**sources, 'program': '# 4.4\n' + TRIAL})
        run(['dpkg', '--unpack', str(archive)])
        run(['systemctl', 'kill', '--signal=KILL', 'rustdesk-update-*'])
        require(running() == '4.3' and call('back', 'too late') != '0', 'a former version could undo a newer update')
        require(version_in(program) == '4.4' and version_in(former) == '4.2', 'the files of the newer update were moved')
        run(['dpkg', '--configure', PACKAGE])
        run(['systemctl', 'daemon-reload'])
        run(['systemctl', 'restart', UNIT])
        eventually(lambda: running() == '4.4', '4.4 does not run')
        done.append('newer-update')

        # As if 4.4 had passed while dpkg put another one in place, and had taken that one back.
        info = os.stat(program / 'rustdesk')
        (state / 'passed').write_text(f'{info.st_ino}:{int(info.st_mtime)}:{info.st_size}\n')
        install('4.5')
        require(version_in(former) == '4.4', 'an outdated version was kept')
        install('4.6')
        require(version_in(former) == '4.4', 'a version that nobody has logged in to was kept')
        done.append('which-is-kept')

        # Back by hand to a version that knows nothing of this.
        install('1.0', released)
        require(not former.exists() and not state.exists(), 'the older version stands beside a kept one')
        config = ['/bin/sh', str(REPO / 'res/DEBIAN/config')]

        def guard_starts():
            subprocess.run(['systemctl', 'start', guard.name], env=ENV, capture_output=True, timeout=20)
            result = ask('systemctl', 'show', '--property=ConditionResult', '--value', guard.name)
            subprocess.run(['systemctl', 'stop', guard.name], env=ENV, capture_output=True, timeout=20)
            return result

        command = Path('/usr/bin/rustdesk')
        run(config)
        run(['systemctl', 'daemon-reload'])
        require(guard.exists() and command.is_symlink() and guard_starts() == 'no', 'the guard starts beside the service')
        command.rename('/usr/bin/rustdesk-away')
        require(guard_starts() == 'yes', 'the guard does not start where the command is missing')
        Path('/usr/bin/rustdesk-away').rename(command)
        install('4.7')
        require(not guard.exists() and not Path('/etc/systemd/system/multi-user.target.wants', guard.name).is_symlink(),
                'the guard outlived the update')
        run(['dpkg', '--purge', PACKAGE])
        require(not any(path.exists() for path in (program, former, state)), 'the purge left files')
        install('1.0', released)
        run(['systemctl', 'disable', UNIT])
        run(config)
        require(not guard.exists(), 'the guard would start a service that is switched off')
        run(['dpkg', '--purge', PACKAGE])
        done.append('guard')
    finally:
        print('DEBIAN_WAY_BACK=' + json.dumps(done), flush=True)
        shutil.rmtree(fixture)
        shutil.rmtree(work)


def main():
    require(os.geteuid() == os.getegid() == 0, 'requires disposable VM root')
    require(REPO.is_dir() and os.statvfs(REPO).f_flag & os.ST_RDONLY,
            'requires the read-only verifier input filesystem')
    require(Path('/proc/1/comm').read_text().strip() == 'systemd'
            and Path('/run/systemd/system').is_dir(), 'requires real guest systemd')
    require('VERSION_CODENAME=bookworm' in Path('/etc/os-release').read_text(),
            'requires the pinned Debian bookworm guest')
    roots = [Path('/root/.config/RustDesk'), Path('/root/.config/rustdesk')]
    neighbor = Path('/etc/rc2.d/S98rustdesk-neighbor')
    for path in [INIT, UNIT_PATH, Path('/etc/systemd/system/rustdesk.service'),
                 Path('/usr/bin/rustdesk'), neighbor, *roots]:
        require(not os.path.lexists(path), f'fixture path already occupied: {path}')
    require(not links(), 'pre-existing RustDesk runlevel links')
    run(['dpkg-query', '-W', PACKAGE], expected=1)
    tools = {}
    for name in ('dpkg', 'dpkg-deb', 'dpkg-query', 'update-rc.d',
                 'deb-systemd-helper', 'deb-systemd-invoke', 'systemctl'):
        path = shutil.which(name, path=ENV['PATH'])
        require(path is not None, f'missing native tool: {name}')
        tools[name] = {'path': path, 'sha256': digest(Path(path).read_bytes())}
    tool_version = run(['dpkg-query', '-W', '-f=${Version}', 'init-system-helpers']).strip()
    sources = {name: (REPO / 'res/DEBIAN' / name).read_bytes()
               for name in ('preinst', 'postinst', 'prerm', 'postrm')}
    sources['init'] = (REPO / 'res/rustdesk.init').read_bytes()
    before = (REPO / 'res/DEBIAN/prerm-before').read_bytes()
    require(digest(before) == BASELINE_SHA, 'historical prerm identity differs')
    identities = {name: digest(value) for name, value in sources.items()}
    artifacts = {}
    with tempfile.TemporaryDirectory(prefix='rustdesk-maintainer-') as directory:
        work = Path(directory)
        baseline = package(work, '1.0', sources, before)
        candidate = package(work, '2.0', sources, sources['prerm'])
        artifacts = {p.name: digest(p.read_bytes()) for p in (baseline, candidate)}
        neighbor.symlink_to('../init.d/rustdesk-neighbor')
        run(['dpkg', '--install', str(baseline)])
        require(status() == 'installed' and INIT.is_file() and service_state() == 'active',
                'baseline package/service did not actually start')
        initial_links = links()
        require(initial_links, 'baseline install did not create actual SysV links')
        run(['update-rc.d', 'rustdesk', 'disable'])
        disabled_links = links()
        require(disabled_links and disabled_links != initial_links
                and all('/S' not in path for path in disabled_links),
                'native helper did not disable actual SysV start links')
        run(['dpkg', '--remove', PACKAGE])
        require(status() == 'config-files' and INIT.is_file() and not links(),
                'baseline did not expose premature loss of disabled SysV state')
        run(['dpkg', '--install', str(baseline)])
        require(links() == initial_links, 'baseline reinstall did not restore unwanted defaults')
        print('DEBIAN_MAINTAINER_BASELINE=' + json.dumps({
            'remove_exit': 0, 'prerm_sha256': BASELINE_SHA,
            'disabled_links': disabled_links, 'removed_links': {},
            'reinstalled_links': links(), 'disabled_state_lost': True}), flush=True)

        run(['dpkg', '--install', str(candidate)])
        candidate_status = status()
        candidate_service = service_state()
        run(['systemctl', 'show', UNIT, '--property=LoadState,ActiveState,SubState,Result,UnitFileState'])
        require(candidate_status == 'installed' and candidate_service == 'inactive',
                f'candidate upgrade state differs: package={candidate_status} service={candidate_service}')
        require(run(['systemctl', 'show', '--property=UnitFileState', '--value', UNIT]).strip()
                == 'disabled', 'upgrade did not preserve native systemd disablement')
        installed = Path('/var/lib/dpkg/info')
        require((installed / f'{PACKAGE}.prerm').read_bytes() == sources['prerm'],
                'dpkg did not install the exact candidate prerm')
        run(['update-rc.d', 'rustdesk', 'disable'])
        candidate_links = links()
        require(candidate_links == disabled_links, 'candidate disabled state differs')
        run(['systemctl', 'start', UNIT])
        require(service_state() == 'active', 'explicit start did not activate the disabled fixture')
        run([str(installed / f'{PACKAGE}.prerm'), 'deconfigure'], maintainer='prerm')
        require(INIT.is_file() and links() == candidate_links and service_state() == 'inactive',
                'deconfigure failed to stop the fixture while preserving init/link state')
        run([str(installed / f'{PACKAGE}.postinst'), 'configure'], maintainer='postinst')
        require(service_state() == 'inactive' and links() == disabled_links,
                'configure did not preserve administrator-disabled startup state')
        run(['systemctl', 'start', UNIT])
        require(service_state() == 'active', 'fixture was not active before package removal')

        run(['dpkg', '--remove', PACKAGE])
        require(status() == 'config-files' and INIT.is_file() and links() == candidate_links,
                'removal did not preserve conffile and runlevel links until purge')
        require(service_state() == 'inactive' and not UNIT_PATH.exists(),
                'package removal left the fixture unit active or installed')
        run(['dpkg', '--install', str(candidate)])
        require(status() == 'installed' and service_state() == 'inactive'
                and links() == disabled_links,
                'candidate reinstallation lost the administrator-disabled SysV state')
        run(['dpkg', '--remove', PACKAGE])
        require(status() == 'config-files' and links() == disabled_links,
                'repeated removal lost the retained disabled state')
        for root in roots:
            write(root / 'owned-fixture', b'purge only this disposable test configuration\n')
        run(['dpkg', '--purge', PACKAGE])
        require(not INIT.exists() and not links() and all(not root.exists() for root in roots),
                'purge did not retire the init script, links and owned configuration')
        remaining = subprocess.run(['dpkg-query', '-W', '-f=${db:Status-Status}', PACKAGE],
                                   env=ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   timeout=5, check=False)
        require((remaining.returncode == 1 and not remaining.stdout)
                or (remaining.returncode == 0 and remaining.stdout == b'not-installed'),
                'purge left the fixture installed in the package database')
        require(neighbor.is_symlink() and os.readlink(neighbor) == '../init.d/rustdesk-neighbor',
                'purge changed the neighboring service link')
        neighbor.unlink()
        removed_and_installed(work, sources)
        refusals(work, sources, candidate)
        updates(sources, {name: (REPO / 'res/DEBIAN' / f'released-{name}').read_bytes()
                          for name in ('preinst', 'postinst', 'prerm', 'postrm', 'unit')})
        way_back(sources, {name: (REPO / 'res/DEBIAN' / f'released-{name}').read_bytes()
                           for name in ('preinst', 'postinst', 'prerm', 'postrm', 'unit')})
        for name in ('preinst', 'postinst', 'prerm', 'postrm'):
            require((REPO / 'res/DEBIAN' / name).read_bytes() == sources[name],
                    f'input changed: {name}')
        require((REPO / 'res/rustdesk.init').read_bytes() == sources['init'], 'init source changed')
    print('DEBIAN_MAINTAINER_ARTIFACTS=' + json.dumps({
        'sources': identities, 'packages': artifacts, 'tools': tools,
        'candidate_disabled_links': disabled_links, 'candidate_purged_links': {},
        'init_system_helpers': tool_version, 'baseline_commit':
        'a5d3fb539999e11bb2a15543fbc70366c1a3df41'}, sort_keys=True), flush=True)
    unit_mounts()
    print(RECEIPT, flush=True)


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == '--inside-unit':
        inside_unit(sys.argv[2])
    else:
        main()
