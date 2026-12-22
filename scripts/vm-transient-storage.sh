# Shared ordinary-user orchestration; the durable run marker is already reserved.
VM_TRANSIENT=
VM_TRANSIENT_ID=
VM_TRANSIENT_ROOT_FD=
VM_STORAGE_MONITOR_PID=
VM_WORKSPACE_ROOT=
VM_RUN_ROOT=
VM_HEAVY_SLOT=
VM_HEAVY_SLOT_FD=
VM_QUEUE_ROOT=
VM_TICKET=
VM_TICKET_FD=
VM_RUN_NAME=
# The caller sets this to 1 when the run changes the shared inputs, so that it runs alone.
VM_WRITES_INPUTS=0
VM_ARTIFACT_ROOT=
VM_RESULT_ROOT=
VM_STORAGE_SECONDS=
readonly VM_STORAGE_SOURCE="$SCRIPT_DIR/vm-transient-storage.py"
if [ "${MODE:-}" = ledger-token-count ]; then
    readonly VM_STORAGE_PROFILE=ledger-token-count
elif [ "${MODE:-}" = fixed-archive-tests ] || [ "${MODE:-}" = windows-service-result-tests ] \
    || [ "${MODE:-}" = pe-canonicalizer-tests ]; then
    readonly VM_STORAGE_PROFILE=fixed-archive-tests
elif [ "${MODE:-}" = debian-package-tests ] || [ "${MODE:-}" = linux-launcher-tests ]; then
    readonly VM_STORAGE_PROFILE=debian-package-tests
elif [ "${MODE:-}" = libyuv-port-tests ]; then
    readonly VM_STORAGE_PROFILE=libyuv-port
elif [ "${MODE:-}:${MEDIA_NOKHWA:-0}" = media-kernel-tests:1 ]; then
    readonly VM_STORAGE_PROFILE=media-nokhwa
elif [ "${MODE:-}" = media-kernel-tests ]; then
    readonly VM_STORAGE_PROFILE=media-kernel-tests
elif [ "${MODE:-}" = authority-smoke ] || [ "${MODE:-}" = dependency-inventory ] \
    || [ "${MODE:-}" = debian-maintainer-tests ] || [ "${MODE:-}" = android-runtime-log-tests ] \
    || [ "${MODE:-}" = network-impairment-probe ]; then
    readonly VM_STORAGE_PROFILE=authority-smoke
elif [ "${MODE:-}:${REQUEST:-}" = transaction:--maintenance-stage-xrandr-runtime-candidate ]; then
    readonly VM_STORAGE_PROFILE=xrandr-acquisition
elif [ "${MODE:-}:${REQUEST:-}" = transaction:--maintenance-discover-gradle-dependencies ]; then
    readonly VM_STORAGE_PROFILE=gradle-discovery
elif [ "${MODE:-}:${REQUEST:-}" = transaction:--maintenance-stage-flutter-engine-sources ]; then
    readonly VM_STORAGE_PROFILE=engine-sources
elif [ "${MODE:-}" = cpace-recovery-tests ]; then
    readonly VM_STORAGE_PROFILE=cpace-recovery-tests
elif [ "${MODE:-}" = linux-service-uid-tests ] || [ "${MODE:-}" = linux-ipc-parent-tests ]; then
    readonly VM_STORAGE_PROFILE=linux-service-uid-tests
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:installer-package ]; then
    readonly VM_STORAGE_PROFILE=installer-package
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = hbb-common-fs:protobuf-parser ]; then
    readonly VM_STORAGE_PROFILE=protobuf-parser
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = hbb-common-fs:tcp-key-transition ]; then
    readonly VM_STORAGE_PROFILE=tcp-key-transition
elif [ "${MODE:-}:${HBB_LOGIND_NATIVE:-}" = hbb-common-fs:1 ]; then
    readonly VM_STORAGE_PROFILE=linux-logind
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = hbb-common-fs:file-metadata ]; then
    # Its image is larger than the one of the other library tests.
    readonly VM_STORAGE_PROFILE=linux-parent-libtest
elif [ "${MODE:-}" = hbb-common-fs ] && [ "${HBB_LOGIND_NATIVE:-}" = 0 ] \
    && [ "${HBB_FUSE_READ_TESTS:-}" = 0 ]; then
    readonly VM_STORAGE_PROFILE=hbb-common-fs
elif [ "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:locales ]; then
    readonly VM_STORAGE_PROFILE=flutter-locales
elif [ "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:password-fields ]; then
    readonly VM_STORAGE_PROFILE=flutter-password-fields
elif [ "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:file-progress ]; then
    readonly VM_STORAGE_PROFILE=flutter-file-progress
elif [ "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:peer-search ]; then
    readonly VM_STORAGE_PROFILE=flutter-peer-search
elif [ "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:audio-input ]; then
    readonly VM_STORAGE_PROFILE=flutter-audio-input
elif [[ "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:draggable-divider \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:menu-button \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:help-button ]]; then
    readonly VM_STORAGE_PROFILE=flutter-divider
elif [[ "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:file-columns \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:trackpad-speed ]]; then
    readonly VM_STORAGE_PROFILE=flutter-file-columns
elif [ "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:keyboard-layout ]; then
    readonly VM_STORAGE_PROFILE=flutter-keyboard-layout
elif [[ "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:credential-dialog \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:screenshot-save ]]; then
    readonly VM_STORAGE_PROFILE=flutter-dialog-tests
elif [[ "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:connect-password \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:terminal-output \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:settings-navigation \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:settings-sidebar \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:mobile-build-date \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:cm-duration \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:desktop-theme \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:peer-data \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:custom-scale \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:combo-box \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:image-quality \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:virtual-mouse-buttons \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:virtual-joystick \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:floating-position \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:clipboard-keystrokes \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:file-search \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:reconnect \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:file-navigation \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:modifier-release \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:auto-disconnect \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:directory-ordering \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:direct-address \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:file-metadata \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:frame-queue \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:share-rdp \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:hold-drag \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:path-labels \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:setting-checkbox \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:list-search \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:credential-badge \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:tab-selection \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:status-refresh \
    || "${MODE:-}:${FLUTTER_TEST_PROFILE:-}" = flutter-model-tests:window-dispatch ]]; then
    readonly VM_STORAGE_PROFILE=flutter-credential-dialog
elif [ "${MODE:-}:${PEER_BUILD_PROFILE:-}" = android-peer-build:bounded ]; then
    readonly VM_STORAGE_PROFILE=linux-service-build
elif [[ "${MODE:-}:${LINUX_RECEIVER_PROFILE:-}" = linux-service-receiver-tests:authorization-timeout \
    || "${MODE:-}:${LINUX_RECEIVER_PROFILE:-}" = linux-service-receiver-tests:committed-requester-exit ]]; then
    readonly VM_STORAGE_PROFILE=linux-service-receiver
elif [ "${MODE:-}:${FLUTTER_APP_BUILD_ONLY:-0}" = flutter-peer-presentation:1 ]; then
    readonly VM_STORAGE_PROFILE=linux-flutter-build
elif [ "${MODE:-}" = linux-flutter-engine-prepare ] || [ "${MODE:-}" = linux-flutter-engine-build ]; then
    readonly VM_STORAGE_PROFILE="$MODE"
elif [ "${MODE:-}:${FLUTTER_APP_REPLAY:-0}" = flutter-peer-presentation:1 ]; then
    case "${FLUTTER_VIEWER_SUSPEND:-0}" in
        0) readonly VM_STORAGE_PROFILE=linux-flutter-replay ;;
        1) readonly VM_STORAGE_PROFILE=linux-flutter-suspend ;;
        *) fail 'VM workload has no admitted storage profile' ;;
    esac
elif [ "${MODE:-}:${ANDROID_STORAGE_TESTS:-0}" = android-emulator-boot:1 ]; then
    readonly VM_STORAGE_PROFILE=android-storage-key
elif [ "${MODE:-}" = android-emulator-app ]; then
    readonly VM_STORAGE_PROFILE=android-app
elif [ "${MODE:-}" = android-emulator-runtime ]; then
    readonly VM_STORAGE_PROFILE=android-replay
elif [ "${MODE:-}" = android-frame-tests ] \
    || [ "${MODE:-}:${X11_FOCUS_ONLY:-0}" = x11-display-tests:1 ]; then
    readonly VM_STORAGE_PROFILE=x11-focus
elif [ "${MODE:-}:${X11_KEY_INPUT_ONLY:-0}" = x11-display-tests:1 ]; then
    readonly VM_STORAGE_PROFILE=x11-key-input
elif [ "${MODE:-}" = linux-pa-authority-tests ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:video-qos ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:video-qos-controller ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:video-vpx ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:option-ack ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:viewer-video ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:recording-output ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:clipboard-filetime ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:resolution-parent ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:viewer-credentials ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:remote-restart ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:viewer-resume ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:local-file-listing ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:android-client-drain ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:cm-read-tick ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:cm-file-log ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:cm-duration ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:idle-timeout ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:file-receive-caller ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:input-revocation ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:clipboard ]; then
    readonly VM_STORAGE_PROFILE=linux-parent-libtest
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:pake-allocation ]; then
    readonly VM_STORAGE_PROFILE=pake-allocation
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:pake-timing ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:pake-backend-default ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:pake-backend-serial ]; then
    readonly VM_STORAGE_PROFILE=pake-timing
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:main-config-key ] \
    || [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:windows-service-protocol ]; then
    readonly VM_STORAGE_PROFILE=main-config-key
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:language-selection ]; then
    readonly VM_STORAGE_PROFILE=language-selection
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:windows-pointer ]; then
    readonly VM_STORAGE_PROFILE=windows-pointer
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:linux-resolution-lifetime ]; then
    readonly VM_STORAGE_PROFILE=linux-resolution-lifetime
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:fusermount-process ]; then
    readonly VM_STORAGE_PROFILE=fusermount-process
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:audio-buffer ]; then
    readonly VM_STORAGE_PROFILE=audio-buffer
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:audio-mailbox ]; then
    readonly VM_STORAGE_PROFILE=audio-mailbox
elif [ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:control-egress ]; then
    readonly VM_STORAGE_PROFILE=control-egress
elif [[ "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:file-block \
    || "${MODE:-}:${RUST_TEST_PROFILE:-}" = android-rust-lifecycle-tests:android-key-modifiers ]]; then
    readonly VM_STORAGE_PROFILE=file-block
else
    case "${MODE:-}" in
        android-emulator-boot|android-emulator-runtime|\
        android-execution-probe|android-owner-tests|android-peer-build|\
        android-rust-lifecycle-tests|android-rust-target-check|\
        apple-conform|cm-file-replay|dart-audit|debian-elf-role-tests|\
        debian-polkit-tests|debian-systemd-lifecycle|\
        flutter-model-tests|flutter-peer-presentation|\
        hbb-common-fs|host-network-tests|linux-flutter-artifact-tests|\
        linux-service-receiver-tests|\
        linux-systemd-notification-tests|rust-audit|transaction|x11-display-tests)
            readonly VM_STORAGE_PROFILE=standard
            ;;
        *) fail 'VM workload has no admitted storage profile' ;;
    esac
fi

# The cache is shared by every worktree. Overlapping builds may be admitted together as
# the last generation; the next one is refused. Retire classified obsolete artifacts before
# admitting a seventeenth generation. Never silently archive or discard a replay input.
vm_artifact_cache_admit() {
    /usr/bin/python3 -B -I -S - "$1" "$2" <<'PY'
import os
import stat
import sys

path, expected = sys.argv[1:]
if os.geteuid() == 0 or os.path.realpath(path) != path:
    raise SystemExit('artifact cache requires an ordinary user and canonical path')
fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
try:
    metadata = os.fstat(fd)
    if (f'{metadata.st_dev}:{metadata.st_ino}' != expected
            or (metadata.st_uid, metadata.st_gid, stat.S_IMODE(metadata.st_mode))
            != (os.geteuid(), os.getegid(), 0o700)):
        raise SystemExit('artifact cache identity or ownership differs')
    with os.scandir(fd) as entries:
        for count, _ in enumerate(entries, 1):
            if count >= 16:
                raise SystemExit('artifact cache is full (16 generations); retire obsolete '
                                 'artifacts before building another generation')
    current = os.stat(path, follow_symlinks=False)
    if (current.st_dev, current.st_ino) != (metadata.st_dev, metadata.st_ino):
        raise SystemExit('artifact cache changed during admission')
finally:
    os.close(fd)
PY
}

# The storage helper alone names the paths, and only after proving that the SSD is mounted.
vm_storage_locate() {
    local located
    located=$(/usr/bin/python3 -I -S "$VM_STORAGE_SOURCE" locate) \
        || fail 'VM storage is unavailable'
    { read -r VM_WORKSPACE_ROOT && read -r VM_RUN_ROOT \
        && read -r VM_ARTIFACT_ROOT && read -r VM_QUEUE_ROOT && read -r VM_HEAVY_SLOT; } <<<"$located" \
        || fail 'VM storage location receipt differs'
}

# Run a background command that the kernel kills when the launcher dies. The process keeps
# its PID and start time across the exec, so its recorded generation stays exact.
vm_bound() {
    exec /usr/bin/python3 -I -S "$VM_STORAGE_SOURCE" bound --parent "$$" --command "$@"
}

# Nothing was tested when resources were taken or short (75, a retry may succeed) or when a
# caller of the launcher holds the slot (2, as for other wrong usage: a retry cannot).
vm_refuse() {
    case "$1" in
        2|75) printf 'VM not admitted; nothing was tested\n' >&2; exit "$1" ;;
    esac
    fail "$2"
}

# Everything bulky belongs on the SSD. PROJECT_STORAGE, which the caller took from the helper, is
# there. Refuse to write to any other disk, such as that of a checkout.
vm_require_ssd() {
    local path device
    device=$(/usr/bin/stat -c '%d' -- "$PROJECT_STORAGE") || fail 'cannot identify the SSD'
    for path in "$@"; do
        [ "$(/usr/bin/stat -c '%d' -- "$path")" = "$device" ] \
            || fail "refusing to write bulk data outside the SSD: $path"
    done
}

# Queue for a turn. The ticket is this run's place in the queue and then its reservation; the
# slot is held in shared mode, so an exclusive job outside the queue never overlaps. Every child
# inherits both, so they last exactly as long as the last process of the run. The wait is a
# background job because the shell handles signals during `wait` only.
vm_storage_preflight() {
    local status=0
    local -a writer=()
    [ -n "$VM_WORKSPACE_ROOT" ] || vm_storage_locate
    VM_TICKET=$(/usr/bin/mktemp "$VM_QUEUE_ROOT/ticket.XXXXXXXXXX") || fail 'cannot create a queue ticket'
    VM_RUN_NAME="run.${VM_TICKET##*.}"
    exec {VM_TICKET_FD}<>"$VM_TICKET" || fail 'cannot open the queue ticket'
    exec {VM_HEAVY_SLOT_FD}<"$VM_HEAVY_SLOT" || fail 'cannot open the RAM-heavy slot'
    [ "$VM_WRITES_INPUTS" -eq 0 ] || writer=(--writer)
    /usr/bin/python3 -I -S "$VM_STORAGE_SOURCE" preflight --memory-mib "$VM_MEMORY" \
        --storage-profile "$VM_STORAGE_PROFILE" --ticket "$VM_TICKET" --ticket-fd "$VM_TICKET_FD" \
        --slot-fd "$VM_HEAVY_SLOT_FD" --parent "$$" "${writer[@]}" \
        --label="${REQUEST:-$MODE}/$VM_STORAGE_PROFILE" --checkout="$REPO_ROOT" &
    wait "$!" || status=$?
    [ "$status" -eq 0 ] || vm_refuse "$status" 'VM admission failed'
}

# A run's workspace, diagnostics and marker carry the name of its ticket, so another run can
# tell them from leftovers: they are live while that ticket is locked.
vm_run_is_live() {
    local ticket="$VM_QUEUE_ROOT/ticket.${1#run.}" status=0
    [ -f "$ticket" ] || return 1
    /usr/bin/flock --shared --nonblock --conflict-exit-code 100 "$ticket" /usr/bin/true || status=$?
    [ "$status" -eq 100 ]
}

reserve_vm_storage() {
    local reserved
    exec {VM_TRANSIENT_ROOT_FD}<"$VM_WORKSPACE_ROOT" \
        || fail 'cannot open the VM workspace root'
    reserved=$(/usr/bin/python3 -I -S "$VM_STORAGE_SOURCE" reserve --memory-mib "$VM_MEMORY" \
        --storage-profile "$VM_STORAGE_PROFILE" --ticket "$VM_TICKET" --root-fd "$VM_TRANSIENT_ROOT_FD") \
        || vm_refuse "$?" 'cannot reserve a bounded VM workspace'
    { read -r VM_TRANSIENT && read -r VM_TRANSIENT_ID && read -r VM_STORAGE_SECONDS; } <<<"$reserved" \
        || fail 'VM workspace reservation receipt is incomplete'
    [[ "$VM_TRANSIENT" == "$VM_WORKSPACE_ROOT"/run.* ]] \
        && [[ "$VM_TRANSIENT_ID" =~ ^[0-9]+:[0-9]+$ ]] \
        && [[ "$VM_STORAGE_SECONDS" =~ ^[0-9]+$ ]] \
        || fail 'VM workspace reservation receipt differs'
    printf '%s\n%s\n' "$VM_TRANSIENT" "$VM_TRANSIENT_ID" >"$RUN/storage.workspace"
    export TMPDIR="$VM_TRANSIENT"
    /usr/bin/python3 -I -S "$VM_STORAGE_SOURCE" watch --memory-mib "$VM_MEMORY" \
        --storage-profile "$VM_STORAGE_PROFILE" --ticket "$VM_TICKET" \
        --workspace "$VM_TRANSIENT" --identity "$VM_TRANSIENT_ID" --parent "$$" \
        --run "$RUN" --ready "$RUN/storage.ready" --stop "$RUN/storage.stop" \
        --receipt "$RUN_ROOT/$MODE-${RUN##*/}.storage.json" --results "$VM_RESULT_ROOT" &
    VM_STORAGE_MONITOR_PID=$!
    for _ in $(/usr/bin/seq 1 100); do
        [ -f "$RUN/storage.ready" ] && return 0
        kill -0 "$VM_STORAGE_MONITOR_PID" 2>/dev/null \
            || fail 'VM storage monitor exited before readiness'
        /usr/bin/sleep 0.05
    done
    fail 'VM storage monitor did not become ready'
}

vm_storage_check() {
    /usr/bin/python3 -I -S "$VM_STORAGE_SOURCE" check --memory-mib "$VM_MEMORY" \
        --storage-profile "$VM_STORAGE_PROFILE" \
        --workspace "$VM_TRANSIENT" --identity "$VM_TRANSIENT_ID" \
        || vm_refuse "$?" 'VM storage admission changed before launch'
}

vm_source_command() (
    ulimit -f 262144 || exit 1
    export TMPDIR="$VM_TRANSIENT"
    "$@"
)

vm_iso_command() (
    ulimit -f 5242880 || exit 1
    export TMPDIR="$VM_TRANSIENT"
    "$@"
)

vm_seed_command() (
    ulimit -f 8192 || exit 1
    export TMPDIR="$VM_TRANSIENT"
    "$@"
)

# Return 0 when everything retired; 2 when it did but the monitor refused the run, or 75 when
# the monitor stopped it because memory or disk ran short; and 1 when an owner or the workspace
# is uncertain.
retire_vm_storage() {
    local joined=$1 monitor_failed=0
    if [ -n "$VM_STORAGE_MONITOR_PID" ]; then
        [ -d "$RUN" ] && [ ! -L "$RUN" ] \
            && [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$RUN")" = \
                 "$RUN_ID:$HOST_UID:$HOST_GID:700" ] || return 1
        (set -o noclobber; printf 'stop\n' >"$RUN/storage.stop") || return 1
        wait "$VM_STORAGE_MONITOR_PID" || monitor_failed=$?
        VM_STORAGE_MONITOR_PID=
    fi
    if [ "$joined" -eq 0 ] && [ -n "$VM_TRANSIENT" ]; then
        /usr/bin/python3 -I -S "$VM_STORAGE_SOURCE" joined --ticket "$VM_TICKET" || return 1
        /usr/bin/python3 -I -S "$CLEANUP_HELPER" --remove-private-root "$VM_TRANSIENT" \
            --expected-identity "$VM_TRANSIENT_ID" || return 1
        VM_TRANSIENT=
        VM_TRANSIENT_ID=
    fi
    if [ -n "$VM_TRANSIENT_ROOT_FD" ]; then
        exec {VM_TRANSIENT_ROOT_FD}<&- || return 1
        VM_TRANSIENT_ROOT_FD=
    fi
    [ "$joined" -eq 0 ] || return 1
    [ "$monitor_failed" -ne 75 ] || return 75
    [ "$monitor_failed" -eq 0 ] || return 2
}

# After a complete cleanup only the diagnostics are left. Keep them under a name that does
# not block the next run, and keep the newest sixteen.
vm_keep_failed_run() {
    local failed_run="$RUN_ROOT/failed.${RUN##*/run.}" name lock
    /usr/bin/mv -T --no-clobber -- "$RUN" "$failed_run" && [ ! -e "$RUN" ] \
        && [ "$(/usr/bin/stat -c '%d:%i' -- "$failed_run")" = "$RUN_ID" ] || return 1
    printf 'the run failed after a complete cleanup; diagnostics: %s\n' "$failed_run" >&2
    # One run at a time retires old diagnostics.
    exec {lock}<"$RUN_ROOT" && /usr/bin/flock --exclusive "$lock" || return 1
    /usr/bin/find "$RUN_ROOT" -mindepth 1 -maxdepth 1 -type d -regextype posix-extended \
        -regex '.*/failed\.[A-Za-z0-9]{10}' -printf '%T@ %f\n' \
        | LC_ALL=C /usr/bin/sort -rn | /usr/bin/tail -n +17 \
        | while read -r _ name; do
            /usr/bin/python3 -I -S "$CLEANUP_HELPER" --remove-private-root "$RUN_ROOT/$name" \
                --expected-identity "$(/usr/bin/stat -c '%d:%i' -- "$RUN_ROOT/$name")" \
                || printf 'cannot retire old diagnostics %s\n' "$RUN_ROOT/$name" >&2
        done
    exec {lock}<&-
}
