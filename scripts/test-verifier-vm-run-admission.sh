#!/usr/bin/env bash
set -Eeuo pipefail
trap 'status=$?; printf "VERIFIER_VM_RUN_ADMISSION_FAILURE line=%s status=%s command=%q\n" "$LINENO" "$status" "$BASH_COMMAND" >&2' ERR

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
uid=$(/usr/bin/id -u)
gid=$(/usr/bin/id -g)
[ "$uid" -ne 0 ] && [ "$gid" -ne 0 ] || exit 1
umask 077
/bin/bash "$SCRIPT_DIR/verify-vm-entry-preflight.sh" >/dev/null
workspace=$(/usr/bin/mktemp -d /tmp/verifier-run-admission.XXXXXXXXXX)
workspace_id=$(/usr/bin/stat -c '%d:%i' -- "$workspace")
success=0
cleanup() {
    local status=$?
    trap - EXIT HUP INT TERM
    /usr/bin/python3 -I -S "$SCRIPT_DIR/verify-private-tree-closure.py" \
        --remove-private-root "$workspace" --expected-identity "$workspace_id" \
        || status=1
    if [ "$status" -eq 0 ] && [ "$success" -eq 1 ]; then
        printf 'VERIFIER_VM_RUN_ADMISSION=pass retained=refused file=refused symlink=refused lock=refused unsafe=refused concurrent=16 winners=1 overlap=2 writer=alone cross_root_marker=refused active_lock=retained engine_capsule=refused cleanup=joined\n'
    fi
    exit "$status"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

for entry in smoke-verifier-vm-authority online-fetch-vm; do
    /usr/bin/awk '
        /^reserve_verifier_run\(\) \{$/ { found++; copy = 1 }
        copy { print; if ($0 == "}") copy = 0 }
        END { if (found != 1 || copy) exit 1 }
    ' "$SCRIPT_DIR/$entry.sh" >"$workspace/$entry.function.sh"
done
/usr/bin/awk '
    /^vm_run_is_live\(\) \{$/ { found++; copy = 1 }
    copy { print; if ($0 == "}") copy = 0 }
    END { if (found != 1 || copy) exit 1 }
' "$SCRIPT_DIR/vm-transient-storage.sh" >>"$workspace/smoke-verifier-vm-authority.function.sh"
/usr/bin/mkdir -m 0700 -- "$workspace/queue"
/usr/bin/awk '
    /^capture_listeners\(\) \{$/ { found++; copy = 1 }
    copy { print; if ($0 == "}") copy = 0 }
    END { if (found != 1 || copy) exit 1 }
' "$SCRIPT_DIR/smoke-verifier-vm-authority.sh" >"$workspace/smoke-verifier-vm-authority.listeners.sh"
/usr/bin/awk '
    /^capture_listeners\(\) \{$/ { found++; copy = 1 }
    copy { print; if ($0 == "}") copy = 0 }
    END { if (found != 1 || copy) exit 1 }
' "$SCRIPT_DIR/online-fetch-vm.sh" >"$workspace/online-fetch-vm.listeners.sh"
/usr/bin/python3 -I -S - "$workspace" <<'PY'
from contextlib import ExitStack
from pathlib import Path
import socket
import subprocess
import sys

environment = {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C', 'HOME': '/nonexistent'}
families = ((socket.AF_INET, '127.0.0.1'), (socket.AF_INET6, '::1'))
types = ((socket.SOCK_STREAM, 'tcp'), (socket.SOCK_DGRAM, 'udp'))

def endpoint(sock, protocol):
    address, port = sock.getsockname()[:2]
    if sock.family == socket.AF_INET6:
        address = '[' + address + ']'
    return protocol + ' ' + address + ':' + str(port)

def bind(stack, family, kind, address, port=0):
    sock = stack.enter_context(socket.socket(family, kind))
    sock.settimeout(2)
    if family == socket.AF_INET6:
        sock.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
    sock.bind((address, port))
    if kind == socket.SOCK_STREAM:
        sock.listen(2)
    return sock

def queues(owned):
    result = subprocess.run(['/usr/bin/ss', '-H', '-lntu'], env=environment,
                            check=True, capture_output=True, text=True, timeout=5)
    values = {}
    for line in result.stdout.splitlines():
        fields = line.split()
        assert len(fields) == 6, fields
        key = fields[0] + ' ' + fields[4]
        if key in owned:
            assert key not in values, key
            values[key] = int(fields[2])
    assert values.keys() == owned, (values, owned)
    return values

for entry in ('smoke-verifier-vm-authority', 'online-fetch-vm'):
    source = str(Path(sys.argv[1]) / (entry + '.listeners.sh'))

    def snapshot():
        result = subprocess.run([
            '/bin/bash', '--noprofile', '--norc', '-c',
            'set -euo pipefail; source "$1"; capture_listeners', 'listener-test', source,
        ], env=environment, check=True, capture_output=True, text=True, timeout=5)
        assert not result.stderr, result.stderr
        lines = result.stdout.splitlines()
        assert lines == sorted(set(lines)), lines
        assert all(len(line.split()) == 2 and line.split()[0] in ('tcp', 'udp')
                   for line in lines), lines
        return set(lines)

    original = snapshot()
    with ExitStack() as stack:
        incumbents = []
        for family, address in families:
            tcp = bind(stack, family, socket.SOCK_STREAM, address)
            udp = bind(stack, family, socket.SOCK_DGRAM, address, tcp.getsockname()[1])
            incumbents.extend(((tcp, 'tcp'), (udp, 'udp')))
        owned = {endpoint(sock, protocol) for sock, protocol in incumbents}
        assert len(owned) == 4 and not owned.intersection(original), owned
        baseline = snapshot()
        assert baseline == original | owned, (baseline, original, owned)
        assert all(value == 0 for value in queues(owned).values())

        for server, protocol in incumbents:
            client = stack.enter_context(socket.socket(server.family, server.type))
            client.settimeout(2)
            client.connect(server.getsockname())
            if protocol == 'udp':
                assert client.send(b'queue-observation') == 17
        assert all(value > 0 for value in queues(owned).values())
        assert snapshot() == baseline, 'traffic-dependent queue state leaked into inventory'

        for family, address in families:
            for kind, protocol in types:
                with ExitStack() as added:
                    server = bind(added, family, kind, address)
                    key = endpoint(server, protocol)
                    assert key not in baseline, key
                    current = snapshot()
                    assert current - baseline == {key}, (entry, current, baseline, key)
                    assert baseline <= current, 'an incumbent endpoint disappeared'
                assert snapshot() == baseline, 'retired test endpoint remains'
    assert snapshot() == original, 'owned listener/client socket cleanup did not converge'
    print(f'VERIFIER_VM_LISTENER_INVENTORY_NATIVE=pass entry={entry} '
          'families=ipv4,ipv6 protocols=tcp,udp paired_ports=2 additions=4 '
          'queue_changes=4 inventory=stable uid=nonroot cleanup=joined',
          file=sys.stderr, flush=True)
PY
/usr/bin/awk '
    /^process_start_time\(\) \{$/ { found++; copy = 1 }
    copy { print; if ($0 == "}") copy = 0 }
    END { if (found != 1 || copy) exit 1 }
' "$SCRIPT_DIR/verify-vm-entry-preflight.sh" >"$workspace/process-start.sh"
/usr/bin/awk '
    /^process_start_time\(\) \{$/ { found++; copy = 1 }
    copy { print; if ($0 == "}") copy = 0 }
    END { if (found != 1 || copy) exit 1 }
' "$SCRIPT_DIR/smoke-android-emulator-boot.sh" >"$workspace/smoke-android-emulator-boot.process.sh"
for entry in smoke-verifier-vm-authority online-fetch-vm; do
    /usr/bin/awk '
        /^(process_stat_fields|process_start_time|is_live_process_generation|is_exact_virtiofsd_process|is_owned_virtiofsd_generation|is_exact_process|is_virtiofsd_generation)\(\) \{$/ { found++; copy = 1 }
        copy { print; if ($0 == "}") copy = 0 }
        END { if (found != 5 || copy) exit 1 }
    ' "$SCRIPT_DIR/$entry.sh" >"$workspace/$entry.process.sh"
done
/usr/bin/python3 -I -S - "$SCRIPT_DIR" "$workspace" <<'PY'
import hashlib
from pathlib import Path
import re
import sys

guest = (Path(sys.argv[1]) / 'smoke-verifier-vm-authority-guest.sh').read_text()
helpers = re.findall(r'^process_start_time\(\) \{\n.*?^\}\n', guest, re.MULTILINE | re.DOTALL)
assert len(helpers) <= 1
start = guest.index('daemon_start="$(')
end = guest.index("\nprintf 'pid=%s start=%s daemon_sha256=%s client_sha256=%s", start)
publication = guest[start:end]
assert 0 < len(publication) <= 1024 and guest.count('daemon_start="$(') == 1
helper = ''.join(helpers)
wrapper = (
    helper + '\ndaemon_published_start() {\n'
    '    local DAEMON_PID=$1 daemon_start\n'
    '    [[ "$DAEMON_PID" =~ ^[1-9][0-9]*$ ]] || return 1\n'
    + publication + '\n'
    '    printf \'%s\\n\' "$daemon_start"\n}\n'
)
(Path(sys.argv[2]) / 'guest-daemon-publisher.process.sh').write_text(wrapper)
print('VERIFIER_VM_DAEMON_PUBLISH_SOURCE=observed '
      f'helper_sha256={hashlib.sha256(helper.encode()).hexdigest()} '
      f'assignment_sha256={hashlib.sha256(publication.encode()).hexdigest()} '
      f'assignment_bytes={len(publication.encode())}', file=sys.stderr, flush=True)
PY
/usr/bin/python3 -I -S - "$workspace" <<'PY'
import ctypes
import json
import os
from pathlib import Path
import subprocess
import sys

libc = ctypes.CDLL(None, use_errno=True)
libc.prctl.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_ulong,
                      ctypes.c_ulong, ctypes.c_ulong]
libc.prctl.restype = ctypes.c_int
original_name = Path('/proc/self/comm').read_bytes()[:-1]
pid = str(os.getpid())
executable = str(Path('/proc/self/exe').resolve(strict=True))
environment = {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C', 'HOME': '/nonexistent'}
names = [('normal', b'rd-kernel-proof'), ('space', b'rd a b'),
         ('parenthesis', b'rd ) ( a b'), ('newline', b'rd)\n x y'),
         ('tab-carriage', b'rd\t x\r y')]

def rename(name):
    if libc.prctl(15, ctypes.cast(ctypes.c_char_p(name), ctypes.c_void_p), 0, 0, 0):
        raise OSError(ctypes.get_errno(), 'PR_SET_NAME failed')

def inspect(action, value, start='', role=executable):
    return subprocess.run([
        '/bin/bash', '--noprofile', '--norc', '-c', '''
set -euo pipefail
fail() { printf "%s\n" "$*" >&2; exit 1; }
source "$1"
VIRTIOFSD_BINARY=$5
case "$2" in
    start)
        if declare -F daemon_published_start >/dev/null; then
            daemon_published_start "$3"
        else
            process_start_time "$3"
        fi ;;
    live) is_live_process_generation "$3" "$4" ;;
    role)
        if declare -F is_exact_virtiofsd_process >/dev/null; then
            is_exact_virtiofsd_process "$3" "$4"
        else
            is_exact_process "$3" "$4" "$5"
        fi ;;
    owned)
        if declare -F is_owned_virtiofsd_generation >/dev/null; then
            is_owned_virtiofsd_generation "$3" "$4"
        else
            is_virtiofsd_generation "$3" "$4"
        fi ;;
    *) exit 1 ;;
esac
''', 'process-stat', source, action, value, start, role,
    ], env=environment, capture_output=True, timeout=5)

def legacy(field, value):
    return subprocess.run(['/usr/bin/awk', '{ print $' + field + ' }',
                           f'/proc/{value}/stat'], env=environment, check=True,
                          capture_output=True, timeout=5).stdout

try:
    for entry in ('verify-vm-entry-preflight', 'smoke-verifier-vm-authority',
                  'online-fetch-vm', 'smoke-android-emulator-boot', 'guest-daemon-publisher'):
        has_generation_checks = entry in ('smoke-verifier-vm-authority', 'online-fetch-vm')
        source = str(Path(sys.argv[1]) / (entry + '.process.sh'
                     if entry != 'verify-vm-entry-preflight' else 'process-start.sh'))
        generation_actions = ('live', 'role', 'owned') if has_generation_checks else ()
        publication_checks = []
        rename(b'rd-kernel-proof')
        baseline = legacy('22', pid)
        assert baseline.strip().isdigit() and int(baseline) > 0
        for label, name in names:
            rename(name)
            current = inspect('start', pid)
            old = legacy('22', pid)
            current_matches = current.returncode == 0 and current.stdout == baseline
            if entry == 'guest-daemon-publisher':
                publication_checks.append(current_matches)
            else:
                assert current_matches, (entry, label, current)
            assert (old == baseline) == (label == 'normal'), (entry, label, old)
            for action in generation_actions:
                accepted = inspect(action, pid, baseline.decode().strip())
                assert accepted.returncode == 0 and not accepted.stdout, (entry, label, action, accepted)
                stale = inspect(action, pid, str(int(baseline) + 1))
                assert stale.returncode != 0 and not stale.stdout, (entry, label, action, stale)
            if has_generation_checks:
                wrong_role = inspect('role', pid, baseline.decode().strip(), '/nonexistent')
                assert wrong_role.returncode != 0 and not wrong_role.stdout, wrong_role

            child = os.fork()
            if child == 0:
                try:
                    rename(name)
                    os._exit(0)
                except BaseException:
                    os._exit(1)
            try:
                exited = os.waitid(os.P_PID, child, os.WEXITED | os.WNOWAIT)
                assert exited.si_code == os.CLD_EXITED and exited.si_status == 0, exited
                fields = Path(f'/proc/{child}/stat').read_bytes().rpartition(b') ')[2].split()
                assert fields[0] == b'Z' and fields[19].isdigit(), fields
                zombie_start = fields[19].decode()
                parsed = inspect('start', str(child))
                child_matches = parsed.returncode == 0 and parsed.stdout == fields[19] + b'\n'
                if entry == 'guest-daemon-publisher':
                    publication_checks.append(child_matches)
                else:
                    assert child_matches, parsed
                for action in generation_actions:
                    refused = inspect(action, str(child), zombie_start)
                    assert refused.returncode != 0 and not refused.stdout, (entry, label, action, refused)
                old_state = legacy('3', str(child))
                assert (old_state == b'Z\n') == (label == 'normal'), (entry, label, old_state)
            finally:
                joined_pid, joined_status = os.waitpid(child, 0)
                assert joined_pid == child and joined_status == 0, (joined_pid, joined_status)
            print(f'VERIFIER_VM_PROCESS_STAT_NATIVE entry={entry} case={label} '
                  f'start={"same" if current_matches else "mismatch"} '
                  f'zombie_start={"same" if child_matches else "mismatch"} '
                  f'generation_checks={has_generation_checks} child=joined',
                  file=sys.stderr, flush=True)
            if entry == 'guest-daemon-publisher':
                print('VERIFIER_VM_DAEMON_STAT=' + json.dumps({
                    'case': label, 'parent_matches': current_matches,
                    'child_matches': child_matches, 'expected': baseline.decode().strip(),
                    'actual': current.stdout.decode().strip(),
                    'child_expected': fields[19].decode(),
                    'child_actual': parsed.stdout.decode().strip(), 'child_joined': True,
                }, sort_keys=True), file=sys.stderr, flush=True)
        missing_pid = str(int(Path('/proc/sys/kernel/pid_max').read_text()) + 1)
        for invalid in ('0', 'self', '../self', '-1', pid + 'x', missing_pid):
            for action in ('start',) + generation_actions:
                refused = inspect(action, invalid, baseline.decode().strip())
                assert refused.returncode != 0 and not refused.stdout, (entry, invalid, action, refused)
        if entry == 'guest-daemon-publisher':
            assert len(publication_checks) == 10
            mismatches = sum(not match for match in publication_checks)
            print(f'VERIFIER_VM_DAEMON_STAT_SUMMARY=observed cases=10 mismatches={mismatches} children=5 joined=5',
                  file=sys.stderr, flush=True)
            assert mismatches == 0, 'daemon publication must retain the kernel start time for every task name'
        print(f'VERIFIER_VM_PROCESS_STAT_NATIVE=pass entry={entry} '
              'comm_cases=5 zombie_cases=5 legacy_start_mismatches=4 legacy_zombie_mismatches=4 '
              f'generation_checks={has_generation_checks} pid=refused missing=refused uid=nonroot cleanup=joined',
              file=sys.stderr, flush=True)
finally:
    rename(original_name)
PY

# The acquisition launcher keeps its runs inside the shared input root; the verifier launcher
# keeps them elsewhere and pairs each run with a marker in that root.
shared_root() {
    case "$function_file" in
        *online-fetch-vm.function.sh) printf '%s\n' "${1%/*}" ;;
        *) printf '%s\n' "$1.inputs" ;;
    esac
}

# WRITES=1 stands for a verifier run that publishes the boot cache. HOLD names a file: the
# caller keeps its reservation until that file exists.
invoke() {
    local inputs=${5:-}
    if [ -z "$inputs" ]; then
        inputs=$(shared_root "$1")
        /usr/bin/mkdir -m 0700 -- "$inputs" 2>/dev/null || [ -d "$inputs" ]
    fi
    /bin/bash --noprofile --norc -c '
        set -euo pipefail
        fail() { printf "%s\n" "$*" >&2; exit 1; }
        source "$1"
        RUN_ROOT=$2
        INPUT_ROOT=$6
        HOST_UID=$(/usr/bin/id -u)
        HOST_GID=$(/usr/bin/id -g)
        MODE=${3:-authority-smoke}
        RUN_MARKER=
        RUN_MARKER_ID=
        RUN_ADMISSION_FD=
        ANDROID_ARTIFACT_STATE_ROOT=${4:-}
        FLUTTER_APP_STATE_ROOT=${4:-}
        FLUTTER_ENGINE_STATE_ROOT=${4:-}
        FLUTTER_APP_BUILD_ONLY=${5:-0}
        VM_WRITES_INPUTS=$7
        VM_QUEUE_ROOT=$8
        ticket=$(/usr/bin/mktemp "$VM_QUEUE_ROOT/ticket.XXXXXXXXXX")
        VM_RUN_NAME=run.${ticket##*.}
        exec {ticket_descriptor}<>"$ticket"
        /usr/bin/flock --exclusive --nonblock "$ticket_descriptor"
        reserve_verifier_run
        [ -n "$RUN_ADMISSION_FD" ] \
            && [ "/proc/$$/fd/$RUN_ADMISSION_FD" -ef "$INPUT_ROOT" ] \
            || fail "shared run-admission descriptor was not retained"
        exec {probe_descriptor}<"$INPUT_ROOT"
        if /usr/bin/flock --exclusive --nonblock "$probe_descriptor"; then
            fail "shared run-admission lock was released before the run"
        fi
        if [ -n "$9" ]; then
            printf "%s %s\n" "$RUN" "$RUN_ID"
            until [ -e "$9" ]; do /usr/bin/sleep 0.02; done
            exit 0
        fi
        exec {RUN_ADMISSION_FD}<&-
        exec {probe_descriptor}<&-
        for descriptor in /proc/$$/fd/*; do
            if [ "$descriptor" -ef "$RUN_ROOT" ] \
               || [ "$descriptor" -ef "$INPUT_ROOT" ]; then
                fail "run-admission descriptor remains open"
            fi
        done
        printf "%s %s\n" "$RUN" "$RUN_ID"
    ' run-admission "$function_file" "$1" "${2:-authority-smoke}" "${3:-}" "${4:-0}" "$inputs" \
        "${WRITES:-0}" "$workspace/queue" "${HOLD:-}"
}

retire_run() {
    local run=$1 run_id=$2 marker=$3/${1##*/}
    /usr/bin/python3 -I -S "$SCRIPT_DIR/verify-private-tree-closure.py" \
        --remove-private-root "$run" --expected-identity "$run_id"
    if [ -d "$marker" ]; then
        /usr/bin/python3 -I -S "$SCRIPT_DIR/verify-private-tree-closure.py" \
            --remove-empty-private-root "$marker" \
            --expected-identity "$(/usr/bin/stat -c '%d:%i' -- "$marker")"
    fi
}

require_refusal() {
    local root=$1 expected=$2
    if invoke "$root" "${3:-authority-smoke}" "${4:-}" "${5:-0}" "${6:-}" >"$workspace/refusal.out" 2>"$workspace/refusal.err"; then
        printf 'Unexpected run admission: %s\n' "$root" >&2
        exit 1
    fi
    [ ! -s "$workspace/refusal.out" ]
    /usr/bin/grep -Fq -- "$expected" "$workspace/refusal.err"
}

run_admission_cases() {
    local entry=$1 scope=$workspace/$1
    local function_file=$workspace/$1.function.sh
    local root result run run_id kind capsule lock_fd index pid winners
    local busy='another verifier run is active or reserving'
    local -a pids
    [ "$entry" = online-fetch-vm ] || busy='another run is changing or using the shared verifier inputs'
    /usr/bin/mkdir -m 0700 -- "$scope"
    root=$scope/retained
    /usr/bin/mkdir -m 0700 -- "$root"
    result=$(invoke "$root")
    run=${result% *}
    run_id=${result##* }
    [[ "$run" == "$root"/run.* ]]
    [ "$run_id" = "$(/usr/bin/stat -c '%d:%i' -- "$run")" ]
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$run")" = "$uid:$gid:700" ]
    require_refusal "$root" 'earlier verifier run remains'
    [ "$(/usr/bin/find "$root" -mindepth 1 -maxdepth 1 -name 'run.*' | /usr/bin/wc -l)" -eq 1 ]
    retire_run "$run" "$run_id" "$(shared_root "$root")"
    result=$(invoke "$root")
    run=${result% *}
    run_id=${result##* }
    /usr/bin/flock --exclusive --nonblock "$root" /usr/bin/true
    if [ "$entry" = online-fetch-vm ]; then
        /usr/bin/flock --exclusive --nonblock "$scope" /usr/bin/true
    fi
    retire_run "$run" "$run_id" "$(shared_root "$root")"

    for kind in file symlink; do
        root=$scope/$kind
        /usr/bin/mkdir -m 0700 -- "$root"
        if [ "$kind" = file ]; then
            : >"$root/run.retained"
        else
            /usr/bin/ln -s -- missing "$root/run.retained"
        fi
        require_refusal "$root" 'earlier verifier run remains'
        [ "$(/usr/bin/find "$root" -mindepth 1 -maxdepth 1 | /usr/bin/wc -l)" -eq 1 ]
    done

    if [ "$entry" = smoke-verifier-vm-authority ]; then
        for kind in directory file symlink; do
            root=$scope/peer-run-$kind
            capsule=$scope/peer-capsule-$kind
            /usr/bin/mkdir -m 0700 -- "$root" "$capsule"
            case "$kind" in
                directory) /usr/bin/mkdir -m 0700 -- "$capsule/retained" ;;
                file) : >"$capsule/retained" ;;
                symlink) /usr/bin/ln -s -- missing "$capsule/retained" ;;
            esac
            result=$(invoke "$root" android-peer-build "$capsule")
            run=${result% *}
            run_id=${result##* }
            retire_run "$run" "$run_id" "$(shared_root "$root")"
            [ "$(/usr/bin/find "$capsule" -mindepth 1 -maxdepth 1 | /usr/bin/wc -l)" -eq 1 ]
            require_refusal "$root" 'an earlier Flutter engine artifact remains' linux-flutter-engine-build "$capsule"
            [ -z "$(/usr/bin/find "$root" -mindepth 1 -maxdepth 1 -print -quit)" ]
            [ "$(/usr/bin/find "$capsule" -mindepth 1 -maxdepth 1 | /usr/bin/wc -l)" -eq 1 ]
        done
    fi

    root=$scope/locked
    /usr/bin/mkdir -m 0700 -- "$root"
    # The verifier launcher locks the shared inputs, the acquisition launcher also its own root.
    if [ "$entry" = smoke-verifier-vm-authority ]; then
        /usr/bin/mkdir -m 0700 -- "$(shared_root "$root")"
        exec {lock_fd}<"$(shared_root "$root")"
    else
        exec {lock_fd}<"$root"
    fi
    /usr/bin/flock --exclusive --nonblock "$lock_fd"
    require_refusal "$root" "$busy"
    [ -z "$(/usr/bin/find "$root" -mindepth 1 -maxdepth 1 -print -quit)" ]
    exec {lock_fd}<&-

    root=$scope/unsafe
    /usr/bin/mkdir -m 0755 -- "$root"
    require_refusal "$root" 'run-root authority differs'
    [ -z "$(/usr/bin/find "$root" -mindepth 1 -maxdepth 1 -print -quit)" ]

    root=$scope/concurrent
    /usr/bin/mkdir -m 0700 -- "$root"
    pids=()
    for index in $(/usr/bin/seq 1 16); do
        WRITES=1 invoke "$root" >"$scope/concurrent.$index.out" \
            2>"$scope/concurrent.$index.err" &
        pids+=("$!")
    done
    winners=0
    for pid in "${pids[@]}"; do
        if wait "$pid"; then winners=$((winners + 1)); fi
    done
    [ "$winners" -eq 1 ] || {
        printf 'VERIFIER_VM_RUN_ADMISSION_FAILURE entry=%s winners=%s expected=1\n' "$entry" "$winners" >&2
        /usr/bin/head -c 512 -- "$scope"/concurrent.*.err >&2
        exit 1
    }
    # Each caller proves its descriptors closed. Global availability is only
    # observable after every contender has joined, not immediately after release.
    /usr/bin/flock --exclusive --nonblock "$root" /usr/bin/true
    if [ "$entry" = online-fetch-vm ]; then
        /usr/bin/flock --exclusive --nonblock "$scope" /usr/bin/true
    fi
    [ "$(/usr/bin/find "$root" -mindepth 1 -maxdepth 1 -name 'run.*' | /usr/bin/wc -l)" -eq 1 ]
    for index in $(/usr/bin/seq 1 16); do
        if [ -s "$scope/concurrent.$index.out" ]; then
            [ ! -s "$scope/concurrent.$index.err" ]
        else
            /usr/bin/grep -Eq \
                "earlier verifier run remains|$busy" \
                "$scope/concurrent.$index.err"
        fi
    done
    printf 'VERIFIER_VM_RUN_ADMISSION_NATIVE entry=%s retained=refused file=refused symlink=refused lock=refused unsafe=refused readmission=pass concurrent=16 winners=1 descriptor=closed\n' "$entry" >&2
}
run_admission_cases smoke-verifier-vm-authority
run_admission_cases online-fetch-vm

shared=$workspace/shared-run-root
direct=$workspace/shared-direct-runs
/usr/bin/mkdir -m 0700 -- "$shared" "$shared/online-fetch-runs" "$direct"
function_file=$workspace/smoke-verifier-vm-authority.function.sh
result=$(invoke "$direct" authority-smoke '' 0 "$shared")
run=${result% *}
run_id=${result##* }
function_file=$workspace/online-fetch-vm.function.sh
require_refusal "$shared/online-fetch-runs" 'earlier verifier run remains' authority-smoke '' 0 "$shared"
retire_run "$run" "$run_id" "$shared"
result=$(invoke "$shared/online-fetch-runs" authority-smoke '' 0 "$shared")
run=${result% *}
run_id=${result##* }
function_file=$workspace/smoke-verifier-vm-authority.function.sh
require_refusal "$direct" 'earlier verifier run remains' authority-smoke '' 0 "$shared"
retire_run "$run" "$run_id" "$shared"
# Two live verifier runs overlap; neither a run that writes the shared inputs nor the
# acquisition launcher starts beside them, and no run starts beside such a writer.
hold_run() {
    local label=$1
    HOLD=$workspace/finish.$label invoke "$direct" authority-smoke '' 0 "$shared" >"$workspace/held.$label" &
    pids+=("$!")
    for _ in $(/usr/bin/seq 1 250); do
        [ -s "$workspace/held.$label" ] && return 0
        /usr/bin/sleep 0.02
    done
    printf 'VERIFIER_VM_OVERLAP_FAILURE run=%s\n' "$label" >&2
    exit 1
}
release_run() {
    : >"$workspace/finish.$1"
    wait "$2"
    result=$(/usr/bin/cat -- "$workspace/held.$1")
    retire_run "${result% *}" "${result##* }" "$shared"
}
smoke_function=$workspace/smoke-verifier-vm-authority.function.sh
function_file=$smoke_function
pids=()
hold_run first
hold_run second
[ "$(/usr/bin/find "$direct" "$shared" -mindepth 1 -maxdepth 1 -name 'run.*' | /usr/bin/wc -l)" -eq 4 ]
WRITES=1 require_refusal "$direct" 'another run is changing or using' authority-smoke '' 0 "$shared"
function_file=$workspace/online-fetch-vm.function.sh
require_refusal "$shared/online-fetch-runs" 'another verifier run is active or reserving' authority-smoke '' 0 "$shared"
function_file=$smoke_function
release_run first "${pids[0]}"
release_run second "${pids[1]}"
pids=()
WRITES=1 hold_run writer
require_refusal "$direct" 'another run is changing or using' authority-smoke '' 0 "$shared"
release_run writer "${pids[0]}"

pids=()
for index in $(/usr/bin/seq 1 16); do
    if [ $((index % 2)) -eq 1 ]; then
        function_file=$workspace/smoke-verifier-vm-authority.function.sh
        root=$direct
    else
        function_file=$workspace/online-fetch-vm.function.sh
        root=$shared/online-fetch-runs
    fi
    WRITES=1 invoke "$root" authority-smoke '' 0 "$shared" >"$shared/concurrent.$index.out" \
        2>"$shared/concurrent.$index.err" &
    pids+=("$!")
done
winners=0
for pid in "${pids[@]}"; do
    if wait "$pid"; then winners=$((winners + 1)); fi
done
[ "$winners" -eq 1 ] || {
    printf 'VERIFIER_VM_CROSS_ROOT_ADMISSION_FAILURE winners=%s expected=1\n' "$winners" >&2
    /usr/bin/head -c 512 -- "$shared"/concurrent.*.err >&2
    exit 1
}
/usr/bin/flock --exclusive --nonblock "$shared" /usr/bin/true
/usr/bin/flock --exclusive --nonblock "$shared/online-fetch-runs" /usr/bin/true
/usr/bin/flock --exclusive --nonblock "$direct" /usr/bin/true
for index in $(/usr/bin/seq 1 16); do
    if [ -s "$shared/concurrent.$index.out" ]; then
        [ ! -s "$shared/concurrent.$index.err" ]
        result=$(/usr/bin/head -n 1 "$shared/concurrent.$index.out")
        run=${result% *}
        run_id=${result##* }
        retire_run "$run" "$run_id" "$shared"
    else
        /usr/bin/grep -Eq \
            'earlier verifier run remains|another verifier run is active or reserving|another run is changing or using' \
            "$shared/concurrent.$index.err"
    fi
done
printf 'VERIFIER_VM_CROSS_ROOT_ADMISSION_NATIVE direct_blocks_acquisition=pass acquisition_blocks_direct=pass concurrent=16 winners=1\n' >&2

scope=$workspace/lifecycle-distinct
shared=$scope/shared
root=$scope/private
/usr/bin/mkdir -m 0700 -- "$scope" "$shared" "$shared/online-fetch-runs" "$root"
function_file=$workspace/smoke-verifier-vm-authority.function.sh
result=$(invoke "$root" authority-smoke '' 0 "$shared")
run=${result% *}
run_id=${result##* }
marker=$(/usr/bin/find "$shared" -mindepth 1 -maxdepth 1 -type d -name 'run.*' -print)
[[ "$marker" == "$shared"/run.* ]]
[ "$marker" != "$run" ] && [ "$run_id" = "$(/usr/bin/stat -c '%d:%i' -- "$run")" ]
[ "${marker##*/}" = "${run##*/}" ]
[ "$(/usr/bin/find "$shared" -mindepth 1 -maxdepth 1 -type d -name 'run.*' | /usr/bin/wc -l)" -eq 1 ]
marker_id=$(/usr/bin/stat -c '%d:%i' -- "$marker")
require_refusal "$shared" 'the run root must differ' authority-smoke '' 0 "$shared"
require_refusal "$root" 'earlier verifier run remains' authority-smoke '' 0 "$shared"
function_file=$workspace/online-fetch-vm.function.sh
require_refusal "$shared/online-fetch-runs" 'earlier verifier run remains' authority-smoke '' 0 "$shared"
/usr/bin/python3 -I -S "$SCRIPT_DIR/verify-private-tree-closure.py" \
    --remove-private-root "$run" --expected-identity "$run_id"
function_file=$workspace/smoke-verifier-vm-authority.function.sh
require_refusal "$root" 'earlier verifier run remains' authority-smoke '' 0 "$shared"
/usr/bin/python3 -I -S "$SCRIPT_DIR/verify-private-tree-closure.py" \
    --remove-empty-private-root "$marker" --expected-identity "$marker_id"
result=$(invoke "$root" authority-smoke '' 0 "$shared")
run=${result% *}
run_id=${result##* }
retire_run "$run" "$run_id" "$shared"
printf 'VERIFIER_VM_DISTINCT_ROOT_ADMISSION_NATIVE marker=blocks-direct-and-acquisition active_lock=retained readmission=pass\n' >&2

root=$workspace/acquisition-old-primitive
/usr/bin/mkdir -m 0700 -- "$root"
/usr/bin/mktemp -d "$root/run.XXXXXXXXXX" >/dev/null
/usr/bin/mktemp -d "$root/run.XXXXXXXXXX" >/dev/null
[ "$(/usr/bin/find "$root" -mindepth 1 -maxdepth 1 -name 'run.*' | /usr/bin/wc -l)" -eq 2 ]
printf 'ONLINE_FETCH_VM_RUN_ADMISSION_NATIVE_AB old_unguarded_mktemp=2 corrected_retained=refused corrected_concurrent=16 winners=1\n' >&2
success=1
