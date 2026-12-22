#!/usr/bin/env python3
"""Run extracted startup/transport code against real Unix listeners in the owned VM."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import select
import shutil
import signal
import socket
import stat
import subprocess
import sys
import time
import tomllib

ROOT = Path('/var/tmp/rustdesk-verifier-authority')
ENV = {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C', 'HOME': '/tmp'}


def require(value, message):
    if not value:
        raise RuntimeError(message)


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def build():
    require(os.getuid() == 1000 and Path('/.dockerenv').is_file(), 'confined builder required')
    repo = Path('/source')
    work = Path('/cargo-target/listener-component')
    work.mkdir()
    spec = importlib.util.spec_from_file_location('listener_parser', repo / 'scripts/verify-linux-service-password-ipc.py')
    parser = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = parser
    spec.loader.exec_module(parser)

    def parsed(path):
        return parser.RustSource.parse(str(path), path.read_text())

    def function(source, name, *, index=None, parent=None):
        starts = [i for i, t in enumerate(source.tokens[:-1]) if t.text == 'fn'
                  and source.tokens[i + 1].text == name and source.brace_parent[i] == parent]
        require(len(starts) == (2 if index is not None else 1), f'ambiguous function: {name}')
        chosen = 0 if index is None else index
        start = starts[chosen]
        if source.tokens[start - 1].text == 'async':
            start -= 1
        body = source.functions(name, parent=parent)[chosen]
        return 'pub(crate) ' + source.text[source.tokens[start].offset:source.tokens[body.end].offset + 1] + '\n'

    fs_source = parsed(repo / 'src/ipc/fs.rs')
    guard = fs_source.impl(('impl', 'Drop', 'for', 'FdGuard'), 'fd guard')
    filesystem = fs_source.text[fs_source.text.index('struct FdGuard(i32);'):fs_source.tokens[guard.end].offset + 1] + '\n'
    for name in ('open_ipc_parent_dir_fd', 'probe_existing_listener', 'current_euid',
                 'expected_ipc_parent_mode', 'verify_linux_service_ipc_namespace',
                 'ensure_secure_ipc_parent_dir'):
        filesystem += function(fs_source, name)
    if fs_source.functions('connect_existing_listener'):
        filesystem += function(fs_source, 'connect_existing_listener')
    if fs_source.functions('prepare_ipc_listener_bind'):
        filesystem += function(fs_source, 'prepare_ipc_listener_bind')
    if fs_source.functions('open_ipc_startup_lock'):
        filesystem += function(fs_source, 'open_ipc_startup_lock')
    if fs_source.functions('ipc_descriptor_directory'):
        filesystem += function(fs_source, 'ipc_descriptor_directory')
    filesystem += function(fs_source, 'restore_ipc_socket_owner_access')
    filesystem += function(fs_source, 'set_ipc_socket_permissions_at')
    binding = fs_source.item('struct', 'IpcListenerBind')
    start = fs_source.all().require(('struct', 'IpcListenerBind'), 'listener binding', unique=True)
    filesystem += 'pub(crate) ' + fs_source.text[fs_source.tokens[start].offset:fs_source.tokens[binding.end].offset + 1] + '\n'
    binding = fs_source.impl(('impl', 'IpcListenerBind'), 'listener binding methods')
    start = fs_source.all().require(('impl', 'IpcListenerBind'), 'listener binding methods', unique=True)
    filesystem += fs_source.text[fs_source.tokens[start].offset:fs_source.tokens[binding.end].offset + 1] + '\n'
    (work / 'filesystem.rs').write_text(filesystem)
    auth = parsed(repo / 'src/ipc/auth.rs')
    identity = ''.join(function(auth, name) for name in (
        'peer_cred_from_fd', 'peer_uid_from_fd', 'peer_pid_from_fd', 'current_exe_canonical_path',
        'executable_paths_match', 'peer_executable_is_current_by_pid', 'validate_linux_root_service_peer'))
    identity += function(auth, 'peer_exe_canonical_path_by_pid', index=0)
    # Root-level helpers have crate visibility rather than a parent module.
    (work / 'identity.rs').write_text(identity.replace('pub(crate) ', ''))
    (work / 'argv_auth.rs').write_text(''.join(function(auth, name) for name in (
        'linux_proc_cmdline_args', 'process_argv_is_exact', 'user_owned_main_server_argv_is_expected',
        'main_server_cmdline_args', 'ensure_peer_executable_matches_current_by_pid',
        'ensure_user_owned_main_server_is_trusted', 'ensure_user_owned_password_server_is_trusted')))
    ipc = parsed(repo / 'src/ipc.rs')
    option_reader = '#[tokio::main(flavor = "current_thread")]\n' + function(ipc, 'get_options')
    for name in ('get_options_async', 'get_options_'):
        if ipc.functions(name):
            option_reader += function(ipc, name)
    (work / 'option_reader.rs').write_text(option_reader)
    core = parsed(repo / 'src/core_main.rs')
    option = core.all().require(('else', 'if', 'args', '[', '0', ']', '==', '"--option"'),
                                'option CLI dispatch', unique=True)
    option = core._block_after(option, core.brace_parent[option], 'option CLI branch')
    option_cli = 'fn run_option(args: &[String]) -> Option<Vec<String>> {\n' + core.text[
        core.tokens[option.start].offset:core.tokens[option.end].offset] + '}\n'
    (work / 'option_cli.rs').write_text(option_cli)
    shutil.copyfile(repo / 'scripts/test-cli-option-read.rs', work / 'cli_option_read.rs')
    transport = ''.join(function(ipc, name) for name in (
        'connect', 'connect_unix_endpoint', 'connect_with_path', 'connect_for_uid'))
    # The Windows definition comes first.
    transport += function(ipc, 'new_listener', index=1)
    listener = ipc.item('struct', 'IpcListener')
    start = ipc.all().require(('struct', 'IpcListener'), 'owned IPC listener', unique=True)
    transport += ipc.text[ipc.tokens[start].offset:ipc.tokens[listener.end].offset + 1] + '\n'
    listener = ipc.impl(('impl', 'IpcListener'), 'IPC listener methods')
    start = ipc.all().require(('impl', 'IpcListener'), 'IPC listener methods', unique=True)
    transport += ipc.text[ipc.tokens[start].offset:ipc.tokens[listener.end].offset + 1] + '\n'
    for name in ('ServiceIpcAccept', 'MainIpcListenerEvent', 'SensitiveMainListenerEvent',
                 'WindowsServiceMainIpcEvent'):
        admission = ipc.item('enum', name)
        start = ipc.all().require(('enum', name), 'admission result', unique=True)
        transport += ipc.text[ipc.tokens[start].offset:ipc.tokens[admission.end].offset + 1] + '\n'
    # Linux definitions come first. The macOS ones differ in their listeners.
    transport += function(ipc, 'next_service_ipc_connection', index=0)
    transport += function(ipc, 'next_main_ipc_event')
    transport += function(ipc, 'next_sensitive_main_listener_event', index=0)
    transport += function(ipc, 'next_windows_service_main_ipc_event')
    (work / 'transport.rs').write_text(transport.replace('pub(crate) ', ''))
    connection = ''
    for name in ('SERVICE_IPC_MAX_FRAME_BYTES', 'MAIN_IPC_MAX_FRAME_BYTES', 'SERVICE_IPC_REQUEST_TIMEOUT_MS',
                 'DESKTOP_URL_IPC_MAX_FRAME_BYTES', 'DESKTOP_URL_IPC_IO_TIMEOUT_MS'):
        start = ipc.all().require(('const', name), 'connection constant', unique=True)
        end = next(i for i in range(start, len(ipc.tokens)) if ipc.tokens[i].text == ';')
        connection += ipc.text[ipc.tokens[start].offset:ipc.tokens[end].offset + 1] + '\n'
    for kind, name in (('enum', 'ServiceIpcRequest'), ('enum', 'ServiceIpcResponse'),
                       ('enum', 'DesktopUrlIpcRequest'), ('struct', 'ConnectionTmpl')):
        body = ipc.item(kind, name)
        start = ipc.all().require((kind, name), 'connection item', unique=True)
        offset = ipc.tokens[start].offset
        if kind == 'enum':
            offset = ipc.text.rindex('#[derive(', 0, offset)
        connection += ipc.text[offset:ipc.tokens[body.end].offset + 1] + '\n'
    methods = ipc.impl(('impl', '<', 'T', '>', 'ConnectionTmpl', '<', 'T', '>'), 'connection methods')
    connection += 'impl<T: AsyncRead + AsyncWrite + Unpin> ConnectionTmpl<T> {\n'
    for name in ('new', 'new_with_max_packet_length', 'new_protected_service', 'new_main', 'new_desktop_url',
                 'send_json', 'send_json_timeout', 'next_json', 'next_json_strict', 'send_service_request_timeout',
                 'send_desktop_url_request_timeout', 'next_desktop_url_request_timeout',
                 'next_service_request_timeout', 'send_service_response_timeout',
                 'next_service_response_timeout', 'next_main_response_timeout',
                 'send_main_request_timeout', 'next_main_timeout',
                 'set_max_packet_length', 'send_raw', 'next_raw'):
        connection += function(ipc, name, parent=methods.start - 1)
    connection += '}\nimpl<T: AsyncRead + AsyncWrite + Unpin + AsRawFd> ConnectionTmpl<T> {\n'
    peers = auth.impl(('impl', '<', 'T', '>', 'ConnectionTmpl', '<', 'T', '>'), 'peer methods')
    connection += ''.join(function(auth, name, parent=peers.start - 1) for name in ('peer_uid', 'peer_pid'))
    connection += '}\n' + function(ipc, 'handle_service_request')
    url_methods = ipc.impl(('impl', 'DesktopUrlIpcRequest'), 'desktop URL request validation')
    connection += 'impl DesktopUrlIpcRequest {\n' + function(ipc, 'validate', parent=url_methods.start - 1) + '}\n'
    (work / 'connection.rs').write_text(connection)
    port = parsed(repo / 'src/ipc/public_port.rs')
    report = port.item('struct', 'Report')
    offset = port.text.rindex('#[derive(', 0, port.tokens[report.start].offset)
    (work / 'public_port.rs').write_text(port.text[offset:port.tokens[report.end].offset + 1] + '\n')
    shutil.copyfile(repo / 'src/public_port_change.rs', work / 'public_port_change.rs')
    (work / 'descriptors.rs').write_text(
        function(parsed(repo / 'src/platform/linux/descriptors.rs'), 'refuse_descriptors'))
    recording = parsed(repo / 'src/ipc/recording_policy.rs')
    outcomes = ''
    for name in ('RecordingPolicyOutcome', 'RecordingOperationStatus'):
        outcome = recording.item('enum', name)
        start = recording.all().require(('enum', name), 'recording outcome', unique=True)
        offset = recording.text.rindex('#[derive(', 0, recording.tokens[start].offset)
        outcomes += recording.text[offset:recording.tokens[outcome.end].offset + 1] + '\n'
    (work / 'recording_outcome.rs').write_text(outcomes)
    server = parsed(repo / 'src/server.rs')
    (work / 'url_server.rs').write_text(function(server, 'start_ipc_url_server'))
    responses = ''
    for name in ('MAIN_IPC_MAX_OPTION_COUNT', 'MAIN_IPC_MAX_OPTION_VALUE_BYTES',
                 'MAIN_IPC_MAX_CONFIG_VALUE_BYTES'):
        start = ipc.all().require(('const', name), 'response constant', unique=True)
        end = next(i for i in range(start, len(ipc.tokens)) if ipc.tokens[i].text == ';')
        responses += ipc.text[ipc.tokens[start].offset:ipc.tokens[end].offset + 1] + '\n'
    main_config = parsed(repo / 'src/ipc/main_config.rs')
    for source, kind, name in (
            (main_config, 'enum', 'MainConfigKey'),
            *((ipc, 'enum', name) for name in ('MainStatusOptionKey', 'IpcMutationResult',
                                             'PasswordMutationStatus', 'MainIpcResponse',
                                             'MainIpcRequest', 'CmAuthConnType')),
            *((ipc, 'struct', name) for name in ('MainStatusOption', 'MainStatusOptions',
                                               'MainStatusSnapshot', 'MainReadinessSnapshot',
                                               'CmConnectionAuthority'))):
        start = source.all().require((kind, name), 'response type', unique=True)
        if name == 'MainStatusOptions':
            end = next(i for i in range(start, len(source.tokens)) if source.tokens[i].text == ';')
        else:
            end = source.item(kind, name).end
        offset = source.text.rindex('#[derive(', 0, source.tokens[start].offset)
        responses += source.text[offset:source.tokens[end].offset + 1] + '\n'
    for name in ('MainStatusOption', 'MainStatusOptions'):
        methods = ipc.impl(('impl', name), 'response validation')
        responses += f'impl {name} {{\n' + function(ipc, 'validate', parent=methods.start - 1) + '}\n'
    if ipc.all().positions(('impl', 'MainIpcResponse')):
        methods = ipc.impl(('impl', 'MainIpcResponse'), 'main response validation')
        responses += 'impl MainIpcResponse {\n' + function(ipc, 'validate', parent=methods.start - 1) + '}\n'
    (work / 'main_responses.rs').write_text(responses)
    (work / 'main_transaction.rs').write_text(''.join(function(ipc, name) for name in (
        'main_ipc_request', 'main_ipc_request_on_stream')))
    shutil.copyfile(repo / 'libs/hbb_common/src/bytes_codec.rs', work / 'bytes_codec.rs')
    shutil.copyfile(repo / 'src/ipc/framed.rs', work / 'framed.rs')
    shutil.copyfile(repo / 'src/incoming_recording_status.rs', work / 'incoming_recording_status.rs')
    config = parsed(repo / 'libs/hbb_common/src/config.rs')
    config_impl = config.impl(('impl', 'Config'), 'Config methods')
    (work / 'config.rs').write_text(
        ''.join(function(config, name) for name in (
            'is_service_ipc_postfix', 'ipc_parent_dir_for_uid', 'own_folder'))
        + 'pub struct Config;\nimpl Config {\n'
        + ''.join(function(config, name, parent=config_impl.start - 1)
                  for name in ('ipc_path', 'ipc_path_for_uid', 'ipc_folder_from_service')) + '}\n')
    shutil.copyfile(repo / 'scripts/test-linux-ipc-listener.rs', work / 'main.rs')
    (work / 'Cargo.toml').write_text('''[package]
name = "ipc-listener-component"
version = "0.0.0"
edition = "2021"
[[bin]]
name = "ipc-listener"
path = "main.rs"
[dependencies]
anyhow = "=1.0.103"
bytes = "=1.11.1"
futures-util = { version = "=0.3.31", features = ["sink"] }
libc = "=0.2.171"
log = "=0.4.22"
serde = { version = "=1.0.228", features = ["derive"] }
serde_json = "=1.0.118"
socket2 = "=0.5.10"
tokio = { version = "=1.44.2", features = ["rt", "net", "time", "io-util", "macros"] }
tokio-util = { version = "=0.7.15", features = ["codec"] }
parity-tokio-ipc = { git = "https://github.com/rustdesk-org/parity-tokio-ipc" }
[profile.dev]
debug = 0
incremental = false
''')
    shutil.copyfile(repo / 'Cargo.lock', work / 'Cargo.lock')
    env = dict(ENV, CARGO_HOME='/tmp/cargo-home', CARGO_TARGET_DIR=str(work / 'target'),
               RUSTC='/usr/local/rustup/toolchains/1.75.0-x86_64-unknown-linux-gnu/bin/rustc')
    command = ['/usr/local/rustup/toolchains/1.75.0-x86_64-unknown-linux-gnu/bin/cargo',
               'build', '--offline', '--manifest-path', str(work / 'Cargo.toml'), '--jobs', '1']
    subprocess.run(command, env=env, check=True, timeout=180)
    root_packages = tomllib.loads((repo / 'Cargo.lock').read_text())['package']
    for package in tomllib.loads((work / 'Cargo.lock').read_text())['package']:
        if package['name'] == 'ipc-listener-component':
            continue
        require(any(all(package.get(k) == p.get(k) for k in ('name', 'version', 'source', 'checksum'))
                    for p in root_packages), f'dependency escaped root lock: {package["name"]}')
    binary = Path('/cargo-target/ipc-listener')
    shutil.copyfile(work / 'target/debug/ipc-listener', binary)
    binary.chmod(0o555)
    require(binary.stat().st_size < 64 * 1024 * 1024, 'binary exceeds bound')
    barrier = Path('/cargo-target/ipc-listener-barrier.so')
    subprocess.run(['/usr/bin/cc', '-shared', '-fPIC', '-Wall', '-Wextra', '-Werror',
                    str(repo / 'scripts/test-linux-ipc-listener-barrier.c'), '-ldl', '-o', str(barrier)],
                   env=ENV, check=True, timeout=30)
    print(f'LINUX_IPC_LISTENER_BUILD=pass artifact_sha256={sha(binary)} '
          f'fs_fragment_sha256={hashlib.sha256(filesystem.encode()).hexdigest()} '
          f'barrier_sha256={sha(barrier)} '
          f'connection_fragment_sha256={hashlib.sha256(connection.encode()).hexdigest()} '
          f'codec_sha256={sha(work / "bytes_codec.rs")} '
          f'reader_sha256={sha(work / "framed.rs")} '
          f'option_reader_sha256={sha(work / "option_reader.rs")} '
          f'option_cli_sha256={sha(work / "option_cli.rs")} '
          f'main_responses_sha256={sha(work / "main_responses.rs")} '
          f'main_transaction_sha256={sha(work / "main_transaction.rs")} '
          f'url_server_sha256={sha(work / "url_server.rs")} '
          'transport=parity-tokio-ipc-root-locked framing=production', flush=True)


def native(expected_sha, barrier_sha):
    require(os.geteuid() == 0 and Path('/run/rustdesk-verifier-vm').stat().st_uid == 0
            and Path('/proc/1/comm').read_text().strip() == 'systemd'
            and sorted(p.name for p in Path('/sys/class/net').iterdir()) == ['lo']
            and Path(__file__).resolve().parent.parent == ROOT / 'focused-rust-test-source',
            'owned zero-NIC VM required')
    artifact = ROOT / 'focused-rust-test-target/ipc-listener'
    metadata = artifact.lstat()
    require(stat.S_ISREG(metadata.st_mode) and metadata.st_uid == 1000 and metadata.st_nlink == 1
            and metadata.st_size < 64 * 1024 * 1024 and sha(artifact) == expected_sha,
            f'artifact differs: uid={metadata.st_uid} links={metadata.st_nlink} size={metadata.st_size}')
    work = ROOT / 'ipc-listener-native'
    work.mkdir(mode=0o755)
    work.chmod(0o755)
    probe = work / 'probe'
    shutil.copyfile(artifact, probe)
    probe.chmod(0o555)
    barrier_input = ROOT / 'focused-rust-test-target/ipc-listener-barrier.so'
    metadata = barrier_input.lstat()
    require(stat.S_ISREG(metadata.st_mode) and metadata.st_uid == 1000 and metadata.st_nlink == 1
            and metadata.st_size < 1048576 and sha(barrier_input) == barrier_sha, 'barrier differs')
    barrier = work / 'barrier.so'
    shutil.copyfile(barrier_input, barrier); barrier.chmod(0o555)
    parents = [Path('/run/RustDesk-service'), Path('/tmp/RustDesk-0'), Path('/tmp/RustDesk-4001')]
    for parent, uid in zip(parents, (0, 0, 4001)):
        require(not os.path.lexists(parent), 'fixture parent already exists')
        parent.mkdir(mode=0o711 if parent == parents[0] else 0o700)
        os.chown(parent, uid, uid)
    fd_before = len(list(Path('/proc/self/fd').iterdir()))
    failures, cases = [], []

    def path(postfix, uid=0):
        return (parents[0] if postfix.startswith('_service') else parents[2] if uid else parents[1]) / ('ipc' + postfix)

    def command(action, postfix, uid=0):
        return dict(args=[str(probe), action, postfix], env=ENV, user=uid, group=uid, extra_groups=[])

    def check(postfix, uid=0, action='try-start'):
        result = subprocess.run(**command(action, postfix, uid), capture_output=True, text=True, timeout=5)
        require(len(result.stdout) + len(result.stderr) < 65536, 'output exceeds bound')
        return result

    def record(name, passed, result):
        cases.append(name)
        if not passed:
            failures.append(name)
        print(f'LINUX_IPC_LISTENER_CASE={"pass" if passed else "fail"} name={name} '
              f'exit={result.returncode} stdout={result.stdout.strip()!r} stderr={result.stderr.strip()!r}', flush=True)

    for uid in (0, 4001):
        for allowed in (False, True):
            endpoint = path('', uid)
            args = [str(probe), '--server']
            if not allowed:
                args.append('synthetic-private-argument')
            child = subprocess.Popen(args, env=dict(ENV, RUSTDESK_ARGV_PEER='1'),
                                     user=uid, group=uid, extra_groups=[],
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.PIPE, text=True)
            try:
                require(select.select([child.stdout], [], [], 5)[0] and child.stdout.readline() == 'READY\n',
                        'argv peer did not start')
                action = 'argv-auth-' + str(allowed).lower()
                result = check('', uid, action=action)
                output, errors = child.communicate(timeout=5)
                passed = result.returncode == 0 and not result.stderr \
                    and result.stdout == f'OK {action} uid={uid} checks=2 cleanup=joined\n' \
                    and child.returncode == 0 and not output and not errors
            finally:
                if child.poll() is None:
                    child.kill(); child.communicate(timeout=5)
                    raise RuntimeError('argv peer did not join normally')
                endpoint.unlink(missing_ok=True)
            record(f'{action}-{uid}', passed, result)

    for label, client_uid, route_uid, peer_uid, dumpable in (
            ('foreign-root-route', 0, 0, 4002, 1),
            ('foreign-user-route', 4001, 4001, 4002, 1),
            ('foreign-root-to-user', 0, 4001, 4002, 1),
            ('foreign-root-peer', 4001, 4001, 0, 1),
            ('root', 0, 0, 0, 1),
            ('user', 4001, 4001, 4001, 1),
            ('nondumpable-user', 4001, 4001, 4001, 0),
            ('nondumpable-root-to-user', 0, 4001, 4001, 0)):
        endpoint = path('', route_uid)
        parent = endpoint.parent
        original = parent.stat()
        # Model an endpoint pre-created by a different user before daemon startup.
        os.chown(parent, peer_uid, peer_uid); parent.chmod(0o711)
        child = subprocess.Popen(**command(f'main-peer-server-{route_uid}-{client_uid}-{dumpable}', '', peer_uid),
                                 stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, text=True)
        try:
            require(select.select([child.stdout], [], [], 5)[0] and child.stdout.readline() == 'READY\n',
                    'main peer listener did not start')
            before = endpoint.lstat()
            require(before.st_uid == peer_uid and stat.S_ISSOCK(before.st_mode), 'main peer socket differs')
            allowed = peer_uid == route_uid
            result = check('', client_uid, action=f'main-peer-client-{route_uid}-{str(allowed).lower()}')
            output, errors = child.communicate(timeout=5)
            after = endpoint.lstat()
            passed = result.returncode == 0 and not result.stderr \
                and result.stdout == f'OK main-peer-client route_uid={route_uid} allowed={str(allowed).lower()} cleanup=joined\n' \
                and child.returncode == 0 and not errors \
                and output == f'OK main-peer-server uid={peer_uid} payloads={2 if allowed else 0} cleanup=joined\n' \
                and (before.st_dev, before.st_ino, before.st_mode, before.st_uid) \
                    == (after.st_dev, after.st_ino, after.st_mode, after.st_uid)
        finally:
            if child.poll() is None:
                child.kill(); child.communicate(timeout=5)
                raise RuntimeError('main peer listener did not join normally')
            endpoint.unlink(missing_ok=True)
            os.chown(parent, original.st_uid, original.st_gid)
            parent.chmod(stat.S_IMODE(original.st_mode))
        record('main-peer-' + label, passed, subprocess.CompletedProcess([], result.returncode,
               result.stdout + output, result.stderr + errors))

    for uid in (0, 4001):
        for scenario in ('success', 'recovery'):
            action = 'url-accept-' + scenario
            result = check('', uid, action=action)
            record(f'{action}-{uid}', result.returncode == 0
                   and result.stdout == f'OK {action} uid={uid} cleanup=joined\n', result)
        for scenario in ('config-oversized', 'config-none', 'status-oversized', 'status-duplicate',
                         'status-count', 'option-oversized', 'option-limit', 'option-none'):
            action = 'main-validation-' + scenario
            result = check('', uid, action=action)
            record(f'{action}-{uid}', result.returncode == 0
                   and result.stdout == f'OK {action} uid={uid} cleanup=joined\n', result)
        for scenario in ('success', 'deadline', 'connect-stall', 'peer-stall'):
            action = 'main-transaction-' + scenario
            result = check('', uid, action=action)
            record(f'{action}-{uid}', result.returncode == 0
                   and result.stdout == f'OK {action} uid={uid} cleanup=joined\n', result)
        for scenario in ('status', 'config', 'shape'):
            action = 'main-response-' + scenario
            result = check('', uid, action=action)
            detail = (' rejected=38 controls=10 retired=2 request_rejected=24 request_controls=18'
                      if scenario == 'shape' else '')
            record(f'{action}-{uid}', result.returncode == 0
                   and result.stdout == f'OK {action} uid={uid}{detail} cleanup=joined\n', result)
        for scenario in ('value', 'missing', 'refused', 'timeout', 'disconnected', 'invalid'):
            result = check('', uid, action='cli-option-' + scenario)
            success = scenario in ('value', 'missing')
            expected_stdout = 'receiver-value\n' if scenario == 'value' else '\n' if success else ''
            expected_stderr = '' if success else f'fixture {scenario}\n'
            record(f'cli-option-{scenario}-{uid}',
                   result.returncode == (0 if success else 1)
                   and result.stdout == expected_stdout and result.stderr == expected_stderr, result)
        for scenario, expected_exit, expected_stderr in (
                ('write', 0, ''), ('write-refused', 1, 'fixture write refused\n'),
                ('no-key', 2, 'usage: rustdesk --option <name> [<value>]\n'),
                ('extra-argument', 2, 'usage: rustdesk --option <name> [<value>]\n'),
                *((f'disabled-{mode}', 1, 'Settings are disabled!\n')
                  for mode in ('read', 'write')),
                *((f'{reason}-{mode}', 1, 'Installation and administrative privileges required!\n')
                  for reason in ('uninstalled', 'nonadmin') for mode in ('read', 'write'))):
            result = check('', uid, action='cli-option-' + scenario)
            record(f'cli-option-{scenario}-{uid}', result.returncode == expected_exit
                   and result.stdout == '' and result.stderr == expected_stderr, result)
        for scenario in ('allocation', 'fragments', 'refusal'):
            action = 'read-' + scenario
            result = check('', uid, action=action)
            record(f'{action}-{uid}', result.returncode == 0
                   and result.stdout == f'OK {action} uid={uid} cleanup=joined\n', result)
        for scenario in ('bounds', 'allocation', 'ipc-bounds', 'ipc-allocation', 'cancel', 'ipc-cancel'):
            action = 'wire-' + scenario
            result = check('', uid, action=action)
            record(f'{action}-{uid}', result.returncode == 0
                   and result.stdout == f'OK {action} uid={uid} cleanup=joined\n', result)
        for scenario in ('bounds', 'streaming', 'failure', 'allocation'):
            action = 'json-' + scenario
            result = check('', uid, action=action)
            record(f'{action}-{uid}', result.returncode == 0
                   and result.stdout.startswith(f'OK {action} uid={uid} observed=')
                   and result.stdout.endswith(' cleanup=joined\n')
                   and result.stdout.count('\n') == 1, result)
        for scenario in ('retry', 'cancel', 'independent'):
            action = 'accept-' + scenario
            result = check('', uid, action=action)
            record(f'{action}-{uid}', result.returncode == 0
                   and result.stdout == f'OK {action} uid={uid} cleanup=joined\n', result)
            for postfix in ('_password', ''):
                path(postfix, uid).unlink(missing_ok=True)
        for scenario in ('backlog', 'sparse', 'cancel'):
            for prefix in ('', 'main-'):
                action = prefix + 'admission-' + scenario
                result = check('', uid, action=action)
                record(f'{action}-{uid}', result.returncode == 0
                       and result.stdout == f'OK {action} uid={uid} cleanup=joined\n', result)
                postfixes = ('_password', '') if prefix else (
                    ('_service_password', '_service') if uid == 0 else ('_password', ''))
                for postfix in postfixes:
                    path(postfix, uid).unlink(missing_ok=True)
        for scenario in ('backlog', 'sparse', 'cancel', 'completion', 'shutdown'):
            action = 'windows-main-admission-' + scenario
            result = check('', uid, action=action)
            record(f'{action}-{uid}', result.returncode == 0
                   and result.stdout == f'OK {action} uid={uid} cleanup=joined\n', result)
            for postfix in ('', '_password'):
                path(postfix, uid).unlink(missing_ok=True)

    for postfix in ('_password', '_service_password', ''):
        uid = 4001 if postfix == '_password' else 0
        endpoint = path(postfix, uid)
        child = subprocess.Popen(**command('listen', postfix, uid), stdin=subprocess.PIPE,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            require(select.select([child.stdout], [], [], 5)[0] and child.stdout.readline() == 'READY\n', 'listener failed')
            before = endpoint.lstat()
            admitted = check(postfix, uid, action='probe')
            result = check(postfix, uid)
            preserved = endpoint.exists() and endpoint.lstat().st_ino == before.st_ino
            passed = admitted.returncode == 0 and admitted.stdout == 'OK alive\n' \
                and result.returncode == 3 and preserved
            endpoint.chmod(0)
            result = check(postfix, uid)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
                peer.settimeout(2); peer.connect(str(endpoint))
                import struct
                identity = struct.unpack('3i', peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[:2]
            record('active-' + (postfix or 'main'), passed and result.returncode == 3
                   and endpoint.lstat().st_ino == before.st_ino and identity == (child.pid, uid), result)
        finally:
            child.communicate('stop\n', timeout=5)
            require(child.returncode == 0, 'listener did not join')
            endpoint.unlink(missing_ok=True)

    # Same executable, different UID: observe real accepted connections and EOF,
    # so refusal cannot pass merely because the foreign listener never started.
    for postfix in ('_service', '_service_password'):
        endpoint = path(postfix)
        parents[0].chmod(0o733)
        child = subprocess.Popen(**command('listen-wrong-uid', postfix, 4001),
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, text=True)
        try:
            require(select.select([child.stdout], [], [], 5)[0] and child.stdout.readline() == 'READY\n',
                    'wrong-UID listener did not start')
            before = endpoint.lstat()
            require(before.st_uid == 4001 and stat.S_ISSOCK(before.st_mode), 'wrong listener owner')
            parents[0].chmod(0o711)
            probed = check(postfix, action='probe')
            started = check(postfix)
            require(select.select([child.stdout], [], [], 5)[0] and child.stdout.readline() == 'NO_PAYLOAD\n',
                    'wrong-UID listener did not observe all empty connections')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
                peer.settimeout(2); peer.connect(str(endpoint))
                import struct
                identity = struct.unpack('3i', peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[:2]
            after = endpoint.lstat()
            output, errors = child.communicate('stop\n', timeout=5)
            record('same-image-wrong-uid-' + postfix, probed.returncode == 4 and not probed.stdout
                   and not probed.stderr and started.returncode == 3 and identity == (child.pid, 4001)
                   and (before.st_dev, before.st_ino, before.st_mode, before.st_uid)
                       == (after.st_dev, after.st_ino, after.st_mode, after.st_uid)
                   and child.returncode == 0 and not output and not errors,
                   subprocess.CompletedProcess([], started.returncode,
                       f'probe_exit={probed.returncode} peer={identity} payload_bytes=0', errors))
        finally:
            if child.poll() is None:
                child.kill(); child.communicate(timeout=5)
                raise RuntimeError('wrong-UID listener did not finish normally')
            endpoint.unlink(missing_ok=True)
            parents[0].chmod(0o711)

    for name, uid in (('backlog-full', 0), ('permission-denied', 4001)):
        endpoint = path('', uid)
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
            listener.bind(str(endpoint)); listener.listen(0)
            before = endpoint.lstat()
            filler = None
            try:
                if uid:
                    endpoint.chmod(0)
                else:
                    filler = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                    filler.settimeout(2); filler.connect(str(endpoint))
                    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as extra:
                        extra.setblocking(False)
                        import errno
                        require(extra.connect_ex(str(endpoint)) == errno.EAGAIN, 'backlog is not full')
                result = check('', uid)
                record(name, result.returncode == 3 and endpoint.exists()
                       and endpoint.lstat().st_ino == before.st_ino
                       and (not uid or stat.S_IMODE(endpoint.lstat().st_mode) == 0), result)
            finally:
                if filler is not None:
                    filler.close()
                endpoint.unlink(missing_ok=True)

    for kind in ('symlink', 'hardlink'):
        endpoint = path('', 4001)
        target = endpoint.with_name('denied-target')
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
            listener.bind(str(target)); listener.listen(8)
            os.chown(target, 4001, 4001); target.chmod(0)
            if kind == 'symlink':
                endpoint.symlink_to(target)
                os.chown(endpoint, 4001, 4001, follow_symlinks=False)
            else:
                os.link(target, endpoint)
            metadata = lambda p: (p.lstat().st_dev, p.lstat().st_ino, p.lstat().st_mode,
                                  p.lstat().st_uid, p.lstat().st_nlink)
            before = (metadata(endpoint), metadata(target))
            try:
                result = check('', 4001)
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
                    peer.settimeout(2); peer.connect(str(endpoint))
                    import struct
                    connected_pid = struct.unpack('3i', peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[0]
                record('permission-denied-' + kind, result.returncode == 3
                       and before == (metadata(endpoint), metadata(target))
                       and connected_pid == os.getpid(), result)
            finally:
                endpoint.unlink(missing_ok=True); target.unlink(missing_ok=True)

    def entry_state(entry):
        if not os.path.lexists(entry):
            return None
        metadata = entry.lstat()
        content = None
        if stat.S_ISLNK(metadata.st_mode):
            content = os.readlink(entry)
        elif stat.S_ISREG(metadata.st_mode):
            require(metadata.st_size <= 1024, 'fixture file exceeded bound')
            content = entry.read_bytes()
        return (metadata.st_dev, metadata.st_ino, metadata.st_mode,
                metadata.st_uid, metadata.st_gid, metadata.st_nlink, content)

    for postfix, uid in (('_service_password', 0), ('_password', 4001)):
        endpoint = path(postfix, uid)
        target = endpoint.with_name('unrelated-target')
        for kind in ('file', 'fifo', 'directory', 'symlink', 'dangling-symlink'):
            if kind == 'file':
                endpoint.write_bytes(b'unrelated data')
            elif kind == 'fifo':
                os.mkfifo(endpoint, 0o600)
            elif kind == 'directory':
                endpoint.mkdir(mode=0o700)
            else:
                if kind == 'symlink':
                    target.write_bytes(b'untouched target')
                    os.chown(target, uid, uid)
                endpoint.symlink_to(target)
            os.chown(endpoint, uid, uid, follow_symlinks=False)
            before = (entry_state(endpoint), entry_state(target))
            try:
                result = check(postfix, uid)
                record(f'non-socket-{kind}-{postfix}', result.returncode == 3
                       and before == (entry_state(endpoint), entry_state(target)), result)
            finally:
                if endpoint.is_dir() and not endpoint.is_symlink():
                    endpoint.rmdir()
                else:
                    endpoint.unlink(missing_ok=True)
                target.unlink(missing_ok=True)
        for kind in ('file', 'directory'):
            pid = endpoint.with_name(endpoint.name + '.pid')
            if kind == 'file':
                pid.write_bytes(b'unrelated marker')
            else:
                pid.mkdir(mode=0o700)
                (pid / 'keep').write_bytes(b'unrelated contents')
            os.chown(pid, uid, uid)
            before = (entry_state(pid), entry_state(pid / 'keep') if kind == 'directory' else None)
            endpoint.parent.chmod((0o711 if uid == 0 else 0o700) | 0o020)
            try:
                result = check(postfix, uid)
                after = (entry_state(pid), entry_state(pid / 'keep') if kind == 'directory' else None)
                record(f'legacy-pid-{kind}-{postfix}', result.returncode == 0
                       and result.stdout == 'OK started\n' and endpoint.is_socket()
                       and before == after, result)
            finally:
                endpoint.unlink(missing_ok=True)
                if pid.is_dir():
                    (pid / 'keep').unlink(); pid.rmdir()
                else:
                    pid.unlink(missing_ok=True)

    endpoint = path('_service_password')
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stale:
        stale.bind(str(endpoint))
    result = check('_service_password')
    record('stale-socket', result.returncode == 0 and result.stdout == 'OK started\n' and endpoint.is_socket(), result)
    endpoint.unlink(missing_ok=True)
    result = check('_service_password')
    record('missing-socket', result.returncode == 0 and result.stdout == 'OK started\n' and endpoint.is_socket(), result)
    endpoint.unlink(missing_ok=True)
    endpoint = path('')
    endpoint.mkdir(); (endpoint / 'keep').write_bytes(b'preserved')
    result = check('')
    record('cleanup-failure', result.returncode == 3 and (endpoint / 'keep').read_bytes() == b'preserved', result)
    (endpoint / 'keep').unlink(); endpoint.rmdir()

    endpoint = path('')
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
        listener.bind(str(endpoint)); listener.listen(8)
        before = endpoint.lstat()
        probed = check('', action='probe')
        result = check('')
        record('foreign-image-live-preserved', probed.returncode == 4 and not probed.stdout
               and not probed.stderr and result.returncode == 3 and endpoint.exists()
               and endpoint.lstat().st_ino == before.st_ino, result)
    endpoint.unlink(missing_ok=True)

    lock = path('_service_password').with_name('ipc_service_password.lock')
    lock.unlink(missing_ok=True)
    for kind in ('symlink', 'fifo', 'writable', 'foreign-owner', 'hardlink', 'readable', 'executable', 'special'):
        target = parents[0] / 'lock-target'
        if kind == 'symlink':
            target.write_bytes(b'keep'); lock.symlink_to(target)
        elif kind == 'fifo':
            os.mkfifo(lock, 0o600)
        else:
            lock.write_bytes(b'keep'); lock.chmod(0o600)
            if kind == 'writable':
                lock.chmod(0o666)
            elif kind == 'foreign-owner':
                os.chown(lock, 4001, 4001)
            elif kind == 'hardlink':
                os.link(lock, target)
            else:
                lock.chmod({'readable': 0o604, 'executable': 0o700, 'special': 0o4600}[kind])
        before = lock.lstat()
        result = check('_service_password')
        after = lock.lstat()
        record('unsafe-lock-' + kind, result.returncode == 3 and not path('_service_password').exists()
               and (before.st_ino, before.st_mode, before.st_uid, before.st_nlink)
               == (after.st_ino, after.st_mode, after.st_uid, after.st_nlink)
               and (kind == 'fifo' or lock.read_bytes() == b'keep'), result)
        lock.unlink(); target.unlink(missing_ok=True)

    # Pause before stale unlink (reservation held), or before reservation acquisition
    # (the asynchronous probe has finished). Each schedule uses real kernel operations.
    schedules = [(schedule, postfix, uid) for schedule in ('unlink', 'flock', 'crash')
                 for postfix, uid in (('_service_password', 0), ('_password', 4001))]
    for schedule, postfix, uid in schedules:
        endpoint = path(postfix, uid)
        label = postfix if schedule == 'unlink' else schedule + '-' + postfix
        other_postfix = '_service' if uid == 0 else ''
        other_endpoint = path(other_postfix, uid)
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stale:
            stale.bind(str(endpoint))
        endpoint.chmod(0o666)
        entered_r, entered_w = os.pipe()
        release_r, release_w = os.pipe()
        children = []
        try:
            launch = command('start', postfix, uid)
            launch['env'] = dict(ENV, LD_PRELOAD=str(barrier), IPC_BARRIER_ENTER=str(entered_w),
                                 IPC_BARRIER_RELEASE=str(release_r), IPC_BARRIER_ENTRY=endpoint.name,
                                 IPC_BARRIER_CALL='flock' if schedule == 'flock' else 'unlink')
            first = subprocess.Popen(**launch, pass_fds=(entered_w, release_r), stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            children.append(first)
            os.close(entered_w); entered_w = None
            os.close(release_r); release_r = None
            require(select.select([entered_r], [], [], 5)[0] and os.read(entered_r, 1) == b'R', 'startup barrier not reached')
            if schedule == 'crash':
                lock = endpoint.with_name(endpoint.name + '.lock')
                lock_before = lock.lstat()
                first.kill(); first.communicate(timeout=5)
                require(first.returncode == -signal.SIGKILL, 'owned crash child did not join')
                children.remove(first)
                result = check(postfix, uid)
                record('crash-recovery-' + postfix, result.returncode == 0
                       and result.stdout == 'OK started\n' and endpoint.is_socket()
                       and lock.lstat().st_ino == lock_before.st_ino, result)
                continue
            second = subprocess.Popen(**command('start', postfix, uid), stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            children.append(second)
            require(select.select([second.stdout], [], [], 5)[0], 'competing startup did not finish')
            second_ready = second.stdout.readline() == 'READY\n'
            if not second_ready:
                second.wait(timeout=5)
            incumbent_inode = endpoint.lstat().st_ino if second_ready else None
            independent = subprocess.Popen(**command('start', other_postfix, uid), stdin=subprocess.PIPE,
                                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            children.append(independent)
            require(select.select([independent.stdout], [], [], 5)[0], 'independent startup did not finish')
            independent_ready = independent.stdout.readline() == 'READY\n'
            record('independent-start-' + label, independent_ready and other_endpoint.is_socket(),
                   subprocess.CompletedProcess([], 0 if independent_ready else 3, '', ''))
            os.write(release_w, b'G'); os.close(release_w); release_w = None
            require(select.select([first.stdout], [], [], 5)[0], 'first startup did not finish')
            first_ready = first.stdout.readline() == 'READY\n'
            if not first_ready:
                first.wait(timeout=5)
            owner, refused = (second, first) if schedule == 'flock' else (first, second)
            owner_ready, refused_ready = (second_ready, first_ready) if schedule == 'flock' else (first_ready, second_ready)
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
                peer.settimeout(2); peer.connect(str(endpoint))
                import struct
                connected_pid, connected_uid, _ = struct.unpack('3i', peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
            result = subprocess.CompletedProcess([], refused.returncode if not refused_ready else 0,
                                                 f'first_ready={first_ready} second_ready={second_ready} connected_pid={connected_pid}', '')
            record('concurrent-start-' + label, owner_ready and not refused_ready and refused.returncode == 3
                   and connected_pid == owner.pid and connected_uid == uid
                   and (schedule != 'flock' or endpoint.lstat().st_ino == incumbent_inode), result)
        finally:
            if release_w is not None:
                try:
                    os.write(release_w, b'G')
                except BrokenPipeError:
                    pass
            for fd in (entered_r, entered_w, release_r, release_w):
                if fd is not None:
                    os.close(fd)
            cleanup_ok = True
            for child in children:
                try:
                    child.communicate('stop\n', timeout=5)
                except subprocess.TimeoutExpired:
                    child.kill(); child.communicate(timeout=5)
                    cleanup_ok = False
                cleanup_ok = cleanup_ok and child.returncode in (0, 3)
            endpoint.unlink(missing_ok=True)
            other_endpoint.unlink(missing_ok=True)
            require(cleanup_ok, 'startup child did not join normally')
        result = check(postfix, uid)
        record('restart-after-contention-' + label, result.returncode == 0
               and result.stdout == 'OK started\n' and endpoint.is_socket(), result)
        endpoint.unlink(missing_ok=True)

    # Kill actual startup after bind, listen or final chmod with an owner-restrictive
    # mask. Hold the old socket inode so replacement cannot pass through inode reuse.
    for stage in ('bind', 'listen', 'chmod'):
        for postfix, uid in (('_service_password', 0), ('_password', 4001)):
            endpoint = path(postfix, uid)
            lock = endpoint.with_name(endpoint.name + '.lock')
            entered_r, entered_w = os.pipe()
            release_r, release_w = os.pipe()
            children, retained = [], None
            try:
                launch = command('start', postfix, uid)
                launch['env'] = dict(ENV, LD_PRELOAD=str(barrier), IPC_BARRIER_ENTER=str(entered_w),
                                     IPC_BARRIER_RELEASE=str(release_r), IPC_BARRIER_CALL=stage,
                                     IPC_BARRIER_PATH=str(endpoint))
                first = subprocess.Popen(**launch, umask=0o777, pass_fds=(entered_w, release_r),
                                         stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                         stderr=subprocess.PIPE, text=True)
                children.append(first)
                os.close(entered_w); entered_w = None
                os.close(release_r); release_r = None
                require(select.select([entered_r], [], [], 5)[0] and os.read(entered_r, 1) == b'R',
                        'post-bind startup barrier not reached')
                retained = os.open(endpoint, os.O_PATH | os.O_NOFOLLOW | os.O_CLOEXEC)
                before = os.fstat(retained)
                lock_before = lock.lstat()
                require(stat.S_ISSOCK(before.st_mode) and before.st_uid == uid
                        and stat.S_IMODE(before.st_mode) == (0o600 if stage == 'chmod' else 0),
                        'crash stage socket metadata differs')
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
                    peer.settimeout(2)
                    import errno
                    connected = peer.connect_ex(str(endpoint))
                    require(connected == (errno.ECONNREFUSED if stage == 'bind' else 0),
                            'crash stage transport differs')
                    if connected == 0:
                        import struct
                        require(struct.unpack('3i', peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[:2]
                                == (first.pid, uid), 'paused listener identity differs')
                first.kill(); first.communicate(timeout=5)
                require(first.returncode == -signal.SIGKILL, 'post-bind crash child did not join')
                children.remove(first)
                require(endpoint.lstat().st_ino == before.st_ino, 'crash socket disappeared')
                recovered = subprocess.Popen(**command('start', postfix, uid), stdin=subprocess.PIPE,
                                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                children.append(recovered)
                require(select.select([recovered.stdout], [], [], 5)[0], 'recovery did not finish')
                started = recovered.stdout.readline() == 'READY\n'
                connected_pid = None
                if started:
                    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
                        peer.settimeout(2); peer.connect(str(endpoint))
                        import struct
                        connected_pid, connected_uid, _ = struct.unpack('3i', peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
                    after = endpoint.lstat()
                    passed = (connected_pid, connected_uid) == (recovered.pid, uid) \
                        and (after.st_dev, after.st_ino) != (before.st_dev, before.st_ino) \
                        and stat.S_IMODE(after.st_mode) == 0o600 and after.st_uid == uid \
                        and lock.lstat().st_ino == lock_before.st_ino
                    output, errors = recovered.communicate('stop\n', timeout=5)
                    passed = passed and recovered.returncode == 0 and not output and not errors
                else:
                    output, errors = recovered.communicate(timeout=5)
                    passed = False
                children.remove(recovered)
                record(f'post-{stage}-crash-{postfix}', passed, subprocess.CompletedProcess(
                    [], recovered.returncode, f'started={started} connected_pid={connected_pid}', errors))
            finally:
                for child in children:
                    if child.poll() is None:
                        child.kill()
                    child.communicate(timeout=5)
                for fd in (entered_r, entered_w, release_r, release_w, retained):
                    if fd is not None:
                        os.close(fd)
                endpoint.unlink(missing_ok=True)

    # Replace a name only after a real bind/listen, or while permission establishment
    # is paused. The controller owns the namespace mutation; no syscall is mocked.
    substitutions = [(stage, kind, postfix, uid)
                     for postfix, uid in (('_service_password', 0), ('_password', 4001))
                     for stage, kinds in (
                         ('listen', ('file', 'fifo', 'directory', 'symlink', 'dangling-symlink',
                                     'foreign-socket', 'hardlink-socket', 'special-socket')),
                         ('socket-mode-before', ('file',)), ('chmod', ('file',)))
                     for kind in kinds]
    substitutions.append(('socket-mode-before', 'chmod-denied', '_password', 4001))
    for stage, kind, postfix, uid in substitutions:
        endpoint = path(postfix, uid)
        bound = endpoint.with_name('retained-bound-socket')
        target = endpoint.with_name('permission-target')
        entered_r, entered_w = os.pipe()
        release_r, release_w = os.pipe()
        child = None
        try:
            launch = command('start', postfix, uid)
            launch['env'] = dict(ENV, LD_PRELOAD=str(barrier), IPC_BARRIER_ENTER=str(entered_w),
                                 IPC_BARRIER_RELEASE=str(release_r), IPC_BARRIER_CALL=stage,
                                 IPC_BARRIER_PATH=str(endpoint))
            child = subprocess.Popen(**launch, umask=0o077, pass_fds=(entered_w, release_r),
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.PIPE, text=True)
            os.close(entered_w); entered_w = None
            os.close(release_r); release_r = None
            require(select.select([entered_r], [], [], 5)[0] and os.read(entered_r, 1) == b'R',
                    'permission barrier not reached')
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
                peer.settimeout(2); peer.connect(str(endpoint))
                import struct
                require(struct.unpack('3i', peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[:2]
                        == (child.pid, uid), 'bound listener identity differs')
            if kind == 'chmod-denied':
                os.chown(endpoint, 0, 0)
            else:
                endpoint.rename(bound)
                if kind == 'file':
                    endpoint.write_bytes(b'unrelated data'); endpoint.chmod(0o400)
                elif kind == 'fifo':
                    os.mkfifo(endpoint, 0o400)
                elif kind == 'directory':
                    endpoint.mkdir(mode=0o700)
                elif kind in ('symlink', 'dangling-symlink'):
                    if kind == 'symlink':
                        target.write_bytes(b'untouched target'); target.chmod(0o400)
                        os.chown(target, uid, uid)
                    endpoint.symlink_to(target)
                else:
                    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as replacement:
                        replacement.bind(str(endpoint))
                    endpoint.chmod(0o400)
                    if kind == 'hardlink-socket':
                        os.link(endpoint, target)
                os.chown(endpoint, (4001 if uid == 0 else 0) if kind == 'foreign-socket' else uid,
                         uid, follow_symlinks=False)
                if kind == 'special-socket':
                    endpoint.chmod(0o4600)
                    require(stat.S_IMODE(endpoint.lstat().st_mode) == 0o4600,
                            'special socket mode was not established')
            before = (entry_state(endpoint), entry_state(target))
            os.write(release_w, b'G'); os.close(release_w); release_w = None
            output, errors = child.communicate('stop\n', timeout=5)
            passed = child.returncode == 3 and not output and errors.startswith('ERR ')
            passed = passed and before == (entry_state(endpoint), entry_state(target))
            if kind == 'chmod-denied':
                passed = passed and 'Operation not permitted' in errors
            record(f'finalize-{stage}-{kind}-{postfix}', passed,
                   subprocess.CompletedProcess([], child.returncode, output, errors))
        finally:
            if child is not None:
                if child.poll() is None:
                    child.kill()
                child.communicate(timeout=5)
            for fd in (entered_r, entered_w, release_r, release_w):
                if fd is not None:
                    os.close(fd)
            for entry in (endpoint, target, bound):
                if entry.is_dir() and not entry.is_symlink():
                    entry.rmdir()
                else:
                    entry.unlink(missing_ok=True)
        # A refused finalization must release the persistent reservation and listener.
        result = check(postfix, uid)
        require(result.returncode == 0 and result.stdout == 'OK started\n' and endpoint.is_socket(),
                'startup did not recover after refused finalization')
        endpoint.unlink()

    # Retaining the lock alone does not retain the parent used by bind/finalization.
    for stage in ('bind-before', 'listen', 'socket-mode-before', 'chmod'):
        for kind in ('directory', 'symlink'):
            for postfix, uid in (('_service_password', 0), ('_password', 4001)):
                endpoint = path(postfix, uid)
                parent = endpoint.parent
                retained_parent = parent.with_name(parent.name + '-retained')
                target_parent = parent.with_name(parent.name + '-replacement')
                require(not os.path.lexists(retained_parent) and not os.path.lexists(target_parent),
                        'parent replacement fixture exists')
                entered_r, entered_w = os.pipe()
                release_r, release_w = os.pipe()
                child, replaced = None, False
                original = entry_state(parent)
                try:
                    launch = command('start', postfix, uid)
                    launch['env'] = dict(ENV, LD_PRELOAD=str(barrier), IPC_BARRIER_ENTER=str(entered_w),
                                         IPC_BARRIER_RELEASE=str(release_r), IPC_BARRIER_CALL=stage,
                                         IPC_BARRIER_PATH=str(endpoint))
                    child = subprocess.Popen(**launch, pass_fds=(entered_w, release_r),
                                             stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                             stderr=subprocess.PIPE, text=True)
                    os.close(entered_w); entered_w = None
                    os.close(release_r); release_r = None
                    require(select.select([entered_r], [], [], 5)[0] and os.read(entered_r, 1) == b'R',
                            'parent replacement barrier not reached')
                    if stage == 'bind-before':
                        require(not os.path.lexists(endpoint), 'bind already created socket')
                    else:
                        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
                            peer.settimeout(2); peer.connect(str(endpoint))
                            import struct
                            require(struct.unpack('3i', peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[:2]
                                    == (child.pid, uid), 'parent fixture listener identity differs')
                    parent.rename(retained_parent); replaced = True
                    replacement = target_parent if kind == 'symlink' else parent
                    replacement.mkdir(mode=0o711 if uid == 0 else 0o700)
                    os.chown(replacement, uid, uid)
                    replacement.chmod(0o711 if uid == 0 else 0o700)
                    require(stat.S_IMODE(replacement.stat().st_mode) == (0o711 if uid == 0 else 0o700),
                            'replacement parent mode differs')
                    if kind == 'symlink':
                        parent.symlink_to(target_parent)
                    (replacement / 'keep').write_bytes(b'untouched replacement')
                    if stage != 'bind-before':
                        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stale:
                            stale.bind(str(endpoint))
                        os.chown(endpoint, uid, uid); endpoint.chmod(0o400)
                    before = (entry_state(parent), entry_state(replacement), entry_state(endpoint),
                              entry_state(replacement / 'keep'), sorted(p.name for p in replacement.iterdir()))
                    os.write(release_w, b'G'); os.close(release_w); release_w = None
                    output, errors = child.communicate('stop\n', timeout=5)
                    after = (entry_state(parent), entry_state(replacement), entry_state(endpoint),
                             entry_state(replacement / 'keep'), sorted(p.name for p in replacement.iterdir()))
                    record(f'parent-swap-{stage}-{kind}-{postfix}', child.returncode == 3
                           and not output and errors.startswith('ERR ') and before == after,
                           subprocess.CompletedProcess([], child.returncode, output, errors))
                finally:
                    if child is not None:
                        if child.poll() is None:
                            child.kill()
                        child.communicate(timeout=5)
                    for fd in (entered_r, entered_w, release_r, release_w):
                        if fd is not None:
                            os.close(fd)
                    if replaced:
                        endpoint.unlink(missing_ok=True)
                        (replacement / 'keep').unlink()
                        if kind == 'symlink':
                            parent.unlink()
                        replacement.rmdir()
                        retained_parent.rename(parent)
                    require(entry_state(parent) == original, 'original parent metadata changed')
                result = check(postfix, uid)
                require(result.returncode == 0 and result.stdout == 'OK started\n' and endpoint.is_socket(),
                        'startup did not recover after parent restoration')
                endpoint.unlink()

    for kind in ('deleted', 'unreadable'):
        endpoint = path('_password', 4001)
        executable = work / 'unlinked-probe'
        launch = command('listen' if kind == 'deleted' else 'listen-unprovable', '_password', 4001)
        if kind == 'deleted':
            shutil.copyfile(probe, executable); executable.chmod(0o555)
            require(sha(executable) == expected_sha, 'identity fixture binary differs')
            launch['args'][0] = str(executable)
        child = subprocess.Popen(**launch, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, text=True)
        try:
            require(select.select([child.stdout], [], [], 5)[0] and child.stdout.readline() == 'READY\n',
                    'identity fixture listener failed')
            before = endpoint.lstat()
            if kind == 'deleted':
                executable.unlink()
                require(os.readlink(f'/proc/{child.pid}/exe').endswith(' (deleted)'), 'executable was not unlinked')
            passed = True
            for action in ('probe', 'try-start'):
                result = check('_password', 4001, action)
                # Its path no longer names our program, so it is a stranger's listener that stays.
                if kind == 'deleted':
                    passed = passed and (result.returncode == 4 if action == 'probe' else
                                         result.returncode == 3 and 'ipc listener is active' in result.stderr)
                else:
                    passed = passed and (result.returncode == 3
                                         and 'Failed to read peer executable link' in result.stderr)
                passed = passed and endpoint.exists() and endpoint.lstat().st_ino == before.st_ino
            record('identity-unavailable-' + kind, passed, result)
        finally:
            child.communicate('stop\n', timeout=5)
            require(child.returncode == 0, 'identity fixture child did not join')
            endpoint.unlink(missing_ok=True); executable.unlink(missing_ok=True)

    for scenario in ('valid', 'unknown-field', 'unknown-type', 'malformed',
                     'oversized', 'truncated', 'silent', 'disconnect'):
        endpoint = path('_service')
        child = subprocess.Popen(**command('service-' + scenario, '_service'),
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            require(select.select([child.stdout], [], [], 5)[0] and child.stdout.readline() == 'READY\n',
                    'service listener failed')
            before = endpoint.lstat()
            passed = True
            elapsed = []
            for action in ('probe', 'try-start'):
                started = time.monotonic()
                result = check('_service', action=action)
                elapsed.append(time.monotonic() - started)
                require(select.select([child.stdout], [], [], 3)[0] and child.stdout.readline() == 'PROBE\n',
                        'typed liveness request was not received')
                preserved = endpoint.exists() and endpoint.lstat().st_ino == before.st_ino
                expected_exit = 0 if scenario == 'valid' and action == 'probe' else 3
                passed = passed and preserved and result.returncode == expected_exit
                if scenario == 'valid':
                    passed = passed and (result.stdout == 'OK alive\n' if action == 'probe'
                                         else 'ipc listener is active' in result.stderr)
                elif scenario in ('unknown-field', 'unknown-type', 'malformed'):
                    passed = passed and 'invalid liveness response' in result.stderr
                elif scenario == 'oversized':
                    passed = passed and 'Too big packet' in result.stderr
                elif scenario == 'truncated':
                    passed = passed and 'incomplete frame at end of stream' in result.stderr
                else:
                    passed = passed and 'liveness read failed' in result.stderr
                passed = passed and elapsed[-1] < 3.0
                if scenario == 'silent':
                    passed = passed and elapsed[-1] >= 0.75
            output, errors = child.communicate(timeout=5)
            passed = passed and child.returncode == 0 and not output and not errors
            record('service-liveness-' + scenario, passed,
                   subprocess.CompletedProcess([], child.returncode, f'seconds={elapsed}', errors))
        finally:
            if child.poll() is None:
                child.kill(); child.communicate(timeout=5)
                raise RuntimeError('service fixture did not complete normally')
            endpoint.unlink(missing_ok=True)
    # Lock creation and recovery must not inherit missing owner access from umask.
    # Parents are already admitted; this tests the endpoint reservation itself.
    for postfix, uid, action in (('_service_password', 0, 'try-start'),
                                  ('_password', 4001, 'try-start'),
                                  ('_password', 4001, 'try-start-nondumpable')):
        endpoint = path(postfix, uid)
        lock = endpoint.with_name(endpoint.name + '.lock')
        for mask in ((0o600,) if action.endswith('nondumpable') else (0o200, 0o400, 0o600)):
            for state in ('fresh', 'recovery'):
                lock.unlink(missing_ok=True)
                before = None
                if state == 'recovery':
                    lock.write_bytes(b'')
                    os.chown(lock, uid, uid)
                    lock.chmod(0o600 & ~mask)
                    before = lock.lstat()
                result = subprocess.run(**command(action, postfix, uid), umask=mask,
                                        capture_output=True, text=True, timeout=5)
                after = lock.lstat()
                record(f'lock-mask-{mask:03o}-{state}-{postfix}-{action}',
                       result.returncode == 0 and result.stdout == 'OK started\n'
                       and endpoint.is_socket() and stat.S_IMODE(after.st_mode) == 0o600
                       and after.st_uid == uid and after.st_nlink == 1
                       and (before is None or (after.st_dev, after.st_ino) == (before.st_dev, before.st_ino)), result)
                endpoint.unlink(missing_ok=True)
                lock.unlink()
    for parent in parents:
        for lock in parent.glob('ipc*.lock'):
            metadata = lock.lstat()
            require(stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1
                    and metadata.st_uid == parent.stat().st_uid and metadata.st_size == 0
                    and stat.S_IMODE(metadata.st_mode) == 0o600, 'startup lock changed')
            lock.unlink()
        parent.rmdir()
    # Start from a missing or unreadable parent, including after an interrupted mkdir.
    for postfix, uid, action in (('_service_password', 0, 'try-start'),
                                  ('_password', 4001, 'try-start'),
                                  ('_password', 4001, 'try-start-nondumpable')):
        endpoint = path(postfix, uid)
        parent = endpoint.parent
        expected_mode = 0o711 if uid == 0 else 0o700
        for mask in ((0o777,) if action.endswith('nondumpable') else (0o400, 0o700, 0o777)):
            for state in ('fresh', 'recovery'):
                require(not os.path.lexists(parent), 'parent fixture already exists')
                before = None
                if state == 'recovery':
                    parent.mkdir(mode=0o700)
                    os.chown(parent, uid, uid)
                    (parent / 'keep').write_bytes(b'untouched')
                    parent.chmod(expected_mode & ~mask)
                    before = parent.lstat()
                result = subprocess.run(**command(action, postfix, uid), umask=mask,
                                        capture_output=True, text=True, timeout=5)
                after = parent.lstat()
                record(f'parent-mask-{mask:03o}-{state}-{postfix}-{action}',
                       result.returncode == 0 and result.stdout == 'OK started\n'
                       and endpoint.is_socket() and after.st_uid == uid
                       and stat.S_IMODE(after.st_mode) == expected_mode
                       and (before is None or ((after.st_dev, after.st_ino) == (before.st_dev, before.st_ino)
                                              and (parent / 'keep').read_bytes() == b'untouched')), result)
                endpoint.unlink(missing_ok=True)
                endpoint.with_name(endpoint.name + '.lock').unlink(missing_ok=True)
                (parent / 'keep').unlink(missing_ok=True)
                parent.rmdir()
    require(len(list(Path('/proc/self/fd').iterdir())) == fd_before, 'descriptor leaked')
    require(sha(probe) == expected_sha and sha(artifact) == expected_sha, 'artifact changed')
    require(sha(barrier) == barrier_sha, 'barrier changed')
    probe.unlink(); barrier.unlink(); work.rmdir()
    require(len(cases) == 262, 'case inventory differs')
    print(f'LINUX_IPC_LISTENER_NATIVE={"fail" if failures else "pass"} cases=262 failures={len(failures)} '
          f'artifact_sha256={expected_sha} cleanup=joined', flush=True)
    require(not failures, 'listener failures: ' + ','.join(failures))


if __name__ == '__main__':
    if sys.argv[1:] == ['build']:
        build()
    elif len(sys.argv) == 4 and sys.argv[1] == 'native':
        native(sys.argv[2], sys.argv[3])
    else:
        raise SystemExit('expected build or native ARTIFACT_SHA256 BARRIER_SHA256')
