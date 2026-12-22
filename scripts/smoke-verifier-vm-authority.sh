#!/usr/bin/env bash
exec /usr/bin/python3 -I -S "$(/usr/bin/dirname -- "${BASH_SOURCE[0]}")/vm-host-network.py" "$@"

# VM_HOST_NETWORK_BODY
set -euo pipefail
umask 077
export PATH=/usr/bin:/bin

readonly HOST_UID="$(/usr/bin/id -u)"
readonly HOST_GID="$(/usr/bin/id -g)"
[ "$HOST_UID" -ne 0 ] \
    || { echo 'verifier-VM authority smoke: host or container-root execution is forbidden' >&2; exit 1; }
[ "$HOST_GID" -ne 0 ] \
    || { echo 'verifier-VM authority smoke: a root primary group is forbidden' >&2; exit 1; }
readonly SCRIPT_DIR="$1"
shift
# shellcheck source=scripts/lib.sh
source "$SCRIPT_DIR/lib.sh"
load_pins

git_closed() {
    /usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
        TMPDIR="${VM_TRANSIENT:-/nonexistent}" \
        GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
        GIT_CONFIG_SYSTEM=/dev/null GIT_TERMINAL_PROMPT=0 \
        GIT_NO_REPLACE_OBJECTS=1 \
        /usr/bin/git --no-replace-objects -c core.hooksPath=/dev/null "$@"
}

# The ignored inputs are on the SSD, for every checkout. This launcher only reads them.
readonly PROJECT_STORAGE

# The Git directory that every linked worktree shares names the main checkout; a standalone
# clone, such as a release snapshot, names itself.
GIT_COMMON_ROOT="$(git_closed -C "$REPO_ROOT" rev-parse --path-format=absolute --git-common-dir)" \
    || { echo 'verifier-VM authority smoke: cannot resolve the shared Git directory' >&2; exit 1; }
readonly GIT_COMMON_ROOT
readonly MAIN_CHECKOUT="${GIT_COMMON_ROOT%/.git}"
[ "$MAIN_CHECKOUT/.git" = "$GIT_COMMON_ROOT" ] \
    && [ -d "$GIT_COMMON_ROOT" ] && [ ! -L "$GIT_COMMON_ROOT" ] \
    && [ "$(/usr/bin/readlink -f -- "$GIT_COMMON_ROOT")" = "$GIT_COMMON_ROOT" ] \
    && [ "$(/usr/bin/stat -c '%u' -- "$MAIN_CHECKOUT")" = "$HOST_UID" ] \
    || { echo 'verifier-VM authority smoke: the main checkout is ambiguous' >&2; exit 1; }

MODE=authority-smoke
BASE_READONLY_TEST=0
FLUTTER_TEST_PROFILE=models
RUST_TEST_PROFILE=integration
NAMED_TEST_ARGUMENTS=()
NAMED_TEST_GROUPS=()
HBB_LOGIND_NATIVE=0
HBB_CONFIG_NATIVE=0
HBB_FUSE_READ_TESTS=0
HBB_SEND_DIGEST_TESTS=0
COUNT_REQUIREMENTS=0
ENGINE_COMPOSITOR_ONLY=0
MEDIA_NOKHWA=0
LINUX_PA_PLAYBACK=0
APPLE_CURSOR_ONLY=0
APPLE_FILE_MODE_ONLY=0
X11_CLIPBOARD_ONLY=0
X11_KEY_INPUT_ONLY=0
X11_FOCUS_ONLY=0
X11_CAPTURE_MAPPING_ONLY=0
X11_CAPTURE_AUTH_ONLY=0
X11_CONTEXTS_ONLY=0
X11_MONITOR_TOPOLOGY_ONLY=0
X11_CURSOR_IMAGE_ONLY=0
LINUX_RECEIVER_PROFILE=focused
PEER_BUILD_PROFILE=default
SERVICE_ARTIFACT_ONLY=0
SERVER_GUESS_LIMITER=0
CM_DIRECTORY_DOWNLOAD=0
LIFECYCLE_ARTIFACT=
LIFECYCLE_ARTIFACT_SHA256=
LIFECYCLE_COMMIT=
DEV_CHECK_ARCHIVE=
FLUTTER_PEER_CANDIDATE=0
FLUTTER_APP_BUILD_ONLY=0
FLUTTER_APP_REPLAY=0
FLUTTER_INSTALLED_SETTINGS=0
FLUTTER_HEAPTRACK=0
FLUTTER_ALLOCATOR=0
FLUTTER_VIEWER_SUSPEND=0
FLUTTER_CLIPBOARD_TEXT=0
FLUTTER_KEYBOARD_INPUT=0
FLUTTER_MOUSE_INPUT=0
FLUTTER_SCREENSHOT_SAVE=0
FLUTTER_RECORDING_DIRECTORY=0
FLUTTER_VIEW_SCALING=0
FLUTTER_IMAGE_QUALITY=0
FLUTTER_QUALITY_RESTART=0
FLUTTER_IMAGE_QUALITY_SAVE_FAILURE=0
FLUTTER_AUDIO_MUTE=0
FLUTTER_SESSION_CLOSE=0
FLUTTER_MONITOR_SWITCH=0
FLUTTER_RECENT_SEARCH=0
FLUTTER_ACCOUNT_STORES=0
FLUTTER_NATIVE_COMPONENTS=0
FLUTTER_THEME_RESTART=0
FLUTTER_LANGUAGE_RESTART=0
FLUTTER_THEME_APPEARANCE=0
FLUTTER_THEME_SAVE_FAILURE=0
FLUTTER_VIEWER_ISOLATION=0
FLUTTER_CAMERA_UNAVAILABLE=0
FLUTTER_CAMERA_SHARED=0
FLUTTER_CAMERA_BUSY=0
FLUTTER_VIEWER_SOAK=0
FLUTTER_INPUT_LATENCY=0
FLUTTER_INPUT_SOAK=0
FLUTTER_CREDENTIAL_RESTART=0
FLUTTER_NETWORK_IMPAIRMENT=0
FLUTTER_APP_COMMIT=
FLUTTER_APP_EXPECTED_MANIFEST_SHA256=
FLUTTER_APP_ENGINE_COMMIT=
FLUTTER_APP_ENGINE_ARCHIVE_SHA256=
FLUTTER_APP_ENGINE_MANIFEST_SHA256=
ANDROID_RUNTIME_ARTIFACT_COMMIT=
ANDROID_RUNTIME_APK_SHA256=
ANDROID_TEST_APK_SHA256=
ANDROID_RUNTIME_SCENARIO=
ANDROID_RUNTIME_EXTENSION=
ANDROID_STORAGE_TESTS=0
ANDROID_RUNTIME_PEER_COMMIT=
ANDROID_RUNTIME_PEER_MANIFEST_SHA256=
case "$#:${1:-}" in
    1:--queue)
        exec /usr/bin/python3 -I -S "$SCRIPT_DIR/vm-transient-storage.py" queue
        ;;
    1:--base-readonly-test)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'base read-only test input/run overrides are forbidden' >&2; exit 2; }
        BASE_READONLY_TEST=1
        MODE=ledger-token-count
        ;;
    0:)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'verifier-VM input/run overrides are lifecycle-internal' >&2; exit 2; }
        ;;
    1:--hbb-common-fs|1:--linux-logind-tests|1:--linux-fuse-read-tests|1:--file-send-digest-tests|1:--file-send-log-tests|1:--file-metadata-tests|1:--writer-retirement-tests|1:--version-number-tests|1:--nfc-conformance-tests|1:--prs-derivation-tests|1:--guess-limiter-tests|1:--config-options-tests|1:--compression-tests|1:--file-logging-tests|1:--protobuf-parser-tests|1:--tcp-key-transition-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused Rust-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=hbb-common-fs
        if [ "$1" = --linux-logind-tests ]; then
            HBB_LOGIND_NATIVE=1
        elif [ "$1" = --linux-fuse-read-tests ]; then
            HBB_FUSE_READ_TESTS=1
        elif [ "$1" = --file-send-digest-tests ]; then
            HBB_SEND_DIGEST_TESTS=1
        elif [ "$1" = --file-send-log-tests ]; then
            RUST_TEST_PROFILE=file-send-log
        elif [ "$1" = --file-metadata-tests ]; then
            RUST_TEST_PROFILE=file-metadata
        elif [ "$1" = --writer-retirement-tests ]; then
            RUST_TEST_PROFILE=writer-retirement
        elif [ "$1" = --version-number-tests ]; then
            RUST_TEST_PROFILE=version-number
        elif [ "$1" = --nfc-conformance-tests ]; then
            RUST_TEST_PROFILE=nfc-conformance
        elif [ "$1" = --prs-derivation-tests ]; then
            RUST_TEST_PROFILE=prs-derivation
        elif [ "$1" = --guess-limiter-tests ]; then
            RUST_TEST_PROFILE=guess-limiter
        elif [ "$1" = --config-options-tests ]; then
            RUST_TEST_PROFILE=config-options
        elif [ "$1" = --compression-tests ]; then
            RUST_TEST_PROFILE=compression
        elif [ "$1" = --file-logging-tests ]; then
            RUST_TEST_PROFILE=file-logging
        elif [ "$1" = --protobuf-parser-tests ]; then
            RUST_TEST_PROFILE=protobuf-parser
        elif [ "$1" = --tcp-key-transition-tests ]; then
            RUST_TEST_PROFILE=tcp-key-transition
        fi
        ;;
    2:--config-options-tests)
        [ "$2" = --service-root ] \
            && [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'native service-config arguments or overrides are invalid' >&2; exit 2; }
        MODE=hbb-common-fs
        RUST_TEST_PROFILE=config-options
        HBB_CONFIG_NATIVE=1
        ;;
    1:--cpace-recovery-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused CPace-recovery input/run overrides are forbidden' >&2; exit 2; }
        MODE=cpace-recovery-tests
        ;;
    1:--linux-pa-authority-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused Linux PulseAudio input/run overrides are forbidden' >&2; exit 2; }
        MODE=linux-pa-authority-tests
        ;;
    2:--linux-pa-authority-tests)
        [ "$2" = --playback ] && [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'invalid playback shard or input/run override' >&2; exit 2; }
        MODE=linux-pa-authority-tests
        LINUX_PA_PLAYBACK=1
        ;;
    1:--linux-service-uid-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused Linux UID-policy input/run overrides are forbidden' >&2; exit 2; }
        MODE=linux-service-uid-tests
        ;;
    1:--linux-ipc-parent-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'IPC parent input/run overrides are forbidden' >&2; exit 2; }
        MODE=linux-ipc-parent-tests
        ;;
    1:--linux-systemd-notification-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'notification-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=linux-systemd-notification-tests
        ;;
    1:--resolution-restoration-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'resolution-restoration input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=resolution-restoration
        ;;
    1:--audio-mailbox-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'audio-mailbox input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=audio-mailbox
        ;;
    1:--clipboard-filetime-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'clipboard timestamp input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=clipboard-filetime
        ;;
    1:--cliprdr-read-component-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'cliprdr component input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=cliprdr-read
        ;;
    1:--control-egress-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'controlled-egress input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=control-egress
        ;;
    1:--android-key-modifier-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android key modifier input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=android-key-modifiers
        ;;
    1:--file-block-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'file-block input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=file-block
        ;;
    1:--fusermount-process-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'FUSE process-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=fusermount-process
        ;;
    1:--fusermount-fd-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'FUSE fd-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=fusermount-fd
        ;;
    1:--audio-buffer-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'audio-buffer input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=audio-buffer
        ;;
    1:--linux-resolution-lifetime-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'resolution-lifetime input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=linux-resolution-lifetime
        ;;
    1:--cm-duration-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'CM duration input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=cm-duration
        ;;
    1:--cm-file-log-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'CM file-log input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=cm-file-log
        ;;
    1:--idle-timeout-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Idle timeout input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=idle-timeout
        ;;
    1:--cm-read-tick-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'CM read-tick input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=cm-read-tick
        ;;
    1:--android-client-drain-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android client-drain input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=android-client-drain
        ;;
    1:--viewer-resume-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'viewer resume-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=viewer-resume
        ;;
    1:--local-file-listing-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'local file-listing input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=local-file-listing
        ;;
    1:--remote-restart-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'remote restart-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=remote-restart
        ;;
    1:--viewer-credential-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'viewer credential-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=viewer-credentials
        ;;
    1:--recording-output-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'recording output input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=recording-output
        ;;
    1:--viewer-video-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'viewer video test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=viewer-video
        ;;
    [5-9]:--named-tests|[1-7][0-9]:--named-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'named-test input/run overrides are forbidden' >&2; exit 2; }
        # The guest command line carries these words unquoted, so their alphabet is closed. A name
        # starts with a letter or digit, so that cargo cannot read it as an option.
        named_test_name='[A-Za-z0-9][A-Za-z0-9_-]{0,63}'
        named_test_target="(lib|(test|bin):$named_test_name)"
        named_test_group=()
        for named_test_word in "${@:2}" +; do
            if [ "$named_test_word" != + ]; then
                named_test_group+=("$named_test_word")
                continue
            fi
            [ "${#named_test_group[@]}" -ge 4 ] \
                && [[ "${named_test_group[0]}" =~ ^$named_test_name$ ]] \
                && [[ "${named_test_group[1]}" =~ ^$named_test_target(,$named_test_target){0,15}$ ]] \
                && [[ "${named_test_group[2]}" =~ ^(-|$named_test_name(,$named_test_name){0,15})$ ]] \
                || { echo 'usage: --named-tests PACKAGE lib|test:NAME|bin:NAME[,...] FEATURE[,...]|- FILTER...|--all [+ PACKAGE ...]' >&2; exit 2; }
            case ",${named_test_group[2]}," in
                *,flutter,*)
                    echo '--named-tests cannot build the flutter feature: it has no generated Rust bridge' >&2
                    exit 2
                    ;;
            esac
            if [ "${named_test_group[*]:3}" != --all ]; then
                for named_test_filter in "${named_test_group[@]:3}"; do
                    [[ "$named_test_filter" =~ ^[A-Za-z0-9_:]{1,200}$ ]] \
                        || { echo "invalid test filter: $named_test_filter" >&2; exit 2; }
                done
            fi
            NAMED_TEST_GROUPS+=("package=${named_test_group[0]} targets=${named_test_group[1]} features=${named_test_group[2]}")
            named_test_group=()
        done
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=named-tests
        NAMED_TEST_ARGUMENTS=("${@:2}")
        ;;
    1:--windows-rust-check)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Windows Rust check input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=windows-rust-check
        ;;
    1:--option-ack-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'option acknowledgement input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=option-ack
        ;;
    1:--video-qos-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'video QoS test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=video-qos
        ;;
    1:--video-qos-controller-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'video QoS controller input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=video-qos-controller
        ;;
    1:--video-vpx-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'VPX input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=video-vpx
        ;;
    1:--linux-resolution-parent-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'resolution parent-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=resolution-parent
        ;;
    1:--linux-file-receive-caller-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'file-receive caller-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=file-receive-caller
        ;;
    1:--pake-allocation-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'PAKE allocation input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=pake-allocation
        ;;
    1:--pake-timing-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'PAKE timing input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=pake-timing
        ;;
    1:--pake-backend-default-tests|1:--pake-backend-serial-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'PAKE backend input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=${1#--}
        RUST_TEST_PROFILE=${RUST_TEST_PROFILE%-tests}
        ;;
    1:--windows-service-protocol-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'service protocol input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=windows-service-protocol
        ;;
    1:--main-config-key-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'main config-key input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=main-config-key
        ;;
    1:--language-selection-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'language-selection input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=language-selection
        ;;
    1:--windows-pointer-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Windows pointer-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=windows-pointer
        ;;
    1:--linux-resource-limit-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'resource-limit input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=linux-resource-limits
        ;;
    1:--linux-xrandr-query-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'xrandr-query input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=linux-xrandr-query
        ;;
    1:--installer-package-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'installer-package input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=installer-package
        ;;
    1:--linux-password-admission-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Linux password admission input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=linux-password-admission
        ;;
    1:--android-rust-lifecycle-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused Android Rust-lifecycle input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        ;;
    2:--android-rust-lifecycle-tests)
        [[ "$2" = --clipboard || "$2" = --whiteboard-presentation \
            || "$2" = --whiteboard-display-lifetime || "$2" = --whiteboard-client \
            || "$2" = --whiteboard-helper-lifetime || "$2" = --input-revocation || "$2" = --input-release || "$2" = --input-lifetime ]] \
            && [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused Rust shard or input/run authority differs' >&2; exit 2; }
        MODE=android-rust-lifecycle-tests
        RUST_TEST_PROFILE=${2#--}
        ;;
    1:--android-rust-target-check)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android Rust target-check input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-rust-target-check
        ;;
    1:--flutter-model-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused Flutter-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=flutter-model-tests
        ;;
    2:--flutter-model-tests)
        [[ "$2" = --frame-queue || "$2" = --direct-address || "$2" = --file-metadata || "$2" = --password-fields || "$2" = --share-rdp || "$2" = --connect-password || "$2" = --credential-dialog || "$2" = --terminal-output || "$2" = --settings-navigation || "$2" = --recording-directory || "$2" = --settings-sidebar || "$2" = --mobile-build-date || "$2" = --cm-duration || "$2" = --desktop-theme || "$2" = --window-dispatch || "$2" = --keyboard-layout || "$2" = --menu-button || "$2" = --help-button || "$2" = --hold-drag || "$2" = --locales || "$2" = --path-labels || "$2" = --setting-checkbox || "$2" = --draggable-divider || "$2" = --list-search || "$2" = --credential-badge || "$2" = --peer-search || "$2" = --tab-selection || "$2" = --connection-page || "$2" = --status-refresh || "$2" = --peer-data || "$2" = --file-progress || "$2" = --file-search || "$2" = --file-columns || "$2" = --screenshot-save || "$2" = --clipboard-keystrokes || "$2" = --floating-position || "$2" = --virtual-joystick || "$2" = --virtual-mouse-buttons || "$2" = --restart-dialog || "$2" = --custom-scale || "$2" = --trackpad-speed || "$2" = --audio-input || "$2" = --reconnect || "$2" = --file-navigation || "$2" = --directory-ordering || "$2" = --modifier-release || "$2" = --auto-disconnect || "$2" = --combo-box || "$2" = --image-quality ]] \
            && [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused Flutter shard or input/run authority differs' >&2; exit 2; }
        MODE=flutter-model-tests
        FLUTTER_TEST_PROFILE=${2#--}
        ;;
    1:--android-owner-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused Android owner-state input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-owner-tests
        ;;
    1:--network-impairment-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'network impairment-probe input/run overrides are forbidden' >&2; exit 2; }
        MODE=network-impairment-probe
        ;;
    1:--android-execution-probe)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android execution-probe input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-execution-probe
        ;;
    1:--android-runtime-log-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android runtime-log test input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-runtime-log-tests
        ;;
    1:--pe-canonicalizer-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'PE canonicalizer input/run overrides are forbidden' >&2; exit 2; }
        MODE=pe-canonicalizer-tests
        ;;
    1:--windows-service-result-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Windows service-result input/run overrides are forbidden' >&2; exit 2; }
        MODE=windows-service-result-tests
        ;;
    1:--fixed-archive-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'fixed-archive test input/run overrides are forbidden' >&2; exit 2; }
        MODE=fixed-archive-tests
        ;;
    1:--debian-elf-role-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Debian ELF-role input/run overrides are forbidden' >&2; exit 2; }
        MODE=debian-elf-role-tests
        ;;
    1:--debian-polkit-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Debian polkit-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=debian-polkit-tests
        ;;
    1:--debian-maintainer-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Debian maintainer-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=debian-maintainer-tests
        ;;
    1:--libyuv-port-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'libyuv port input/run overrides are forbidden' >&2; exit 2; }
        MODE=libyuv-port-tests
        ;;
    1:--linux-launcher-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Linux launcher input/run overrides are forbidden' >&2; exit 2; }
        MODE=linux-launcher-tests
        ;;
    1:--debian-package-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Debian package-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=debian-package-tests
        ;;
    1:--dependency-inventory)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'dependency inventory input/run overrides are forbidden' >&2; exit 2; }
        MODE=dependency-inventory
        ;;
    1:--ledger-token-count|2:--ledger-token-count)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'ledger token-count input/run overrides are forbidden' >&2; exit 2; }
        if [ "$#" -eq 2 ]; then
            [ "$2" = --requirements ] || { echo 'unknown token-count option' >&2; exit 2; }
            COUNT_REQUIREMENTS=1
        fi
        MODE=ledger-token-count
        ;;
    1:--media-kernel-tests|2:--media-kernel-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'media kernel input/run overrides are forbidden' >&2; exit 2; }
        MODE=media-kernel-tests
        if [ "$#" -eq 2 ]; then
            [ "$2" = --nokhwa ] || { echo 'unknown media workload' >&2; exit 2; }
            MEDIA_NOKHWA=1
        fi
        ;;
    1:--host-network-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'host network test input/run overrides are forbidden' >&2; exit 2; }
        MODE=host-network-tests
        ;;
    5:--linux-service-receiver-tests|5:--linux-service-convergence-failure-tests|5:--linux-service-notification-failure-tests|5:--linux-service-network-drain-tests|5:--linux-service-authorization-timeout-tests|5:--linux-service-committed-requester-exit-tests|5:--linux-service-startup-tests|5:--linux-service-incumbent-tests|5:--linux-service-collision-tests|5:--linux-service-exclusive-tests|5:--linux-service-desktop-exclusive-tests|5:--linux-service-crash-tests|5:--linux-service-child-crash-tests|5:--linux-service-parent-death-tests|5:--linux-service-handoff-tests|5:--linux-service-stopped-child-tests|5:--linux-service-record-cleanup-tests|5:--linux-service-recovery-refusal-tests|5:--linux-service-openrc-tests|5:--linux-service-limiter-tests|5:--linux-service-owner-access-tests)
        [ "$2" = --peer-commit ] && [ "$4" = --peer-manifest-sha256 ] \
            && [[ "$3" =~ ^[0-9a-f]{40}$ ]] && [[ "$5" =~ ^[0-9a-f]{64}$ ]] \
            && [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Linux receiver artifact arguments or overrides differ' >&2; exit 2; }
        MODE=linux-service-receiver-tests
        if [ "$1" = --linux-service-convergence-failure-tests ]; then
            LINUX_RECEIVER_PROFILE=convergence-failure
        elif [ "$1" = --linux-service-notification-failure-tests ]; then
            LINUX_RECEIVER_PROFILE=notification-failure
        elif [ "$1" = --linux-service-network-drain-tests ]; then
            LINUX_RECEIVER_PROFILE=network-drain
        elif [ "$1" = --linux-service-authorization-timeout-tests ]; then
            LINUX_RECEIVER_PROFILE=authorization-timeout
        elif [ "$1" = --linux-service-committed-requester-exit-tests ]; then
            LINUX_RECEIVER_PROFILE=committed-requester-exit
        elif [ "$1" = --linux-service-startup-tests ]; then
            LINUX_RECEIVER_PROFILE=startup
        elif [ "$1" = --linux-service-incumbent-tests ]; then
            LINUX_RECEIVER_PROFILE=incumbent
        elif [ "$1" = --linux-service-collision-tests ]; then
            LINUX_RECEIVER_PROFILE=collision
        elif [ "$1" = --linux-service-exclusive-tests ]; then
            LINUX_RECEIVER_PROFILE=exclusive
        elif [ "$1" = --linux-service-desktop-exclusive-tests ]; then
            LINUX_RECEIVER_PROFILE=desktop-exclusive
        elif [ "$1" = --linux-service-crash-tests ]; then
            LINUX_RECEIVER_PROFILE=crash
        elif [ "$1" = --linux-service-child-crash-tests ]; then
            LINUX_RECEIVER_PROFILE=child-crash
        elif [ "$1" = --linux-service-parent-death-tests ]; then
            LINUX_RECEIVER_PROFILE=parent-death
        elif [ "$1" = --linux-service-handoff-tests ]; then
            LINUX_RECEIVER_PROFILE=handoff
        elif [ "$1" = --linux-service-openrc-tests ]; then
            LINUX_RECEIVER_PROFILE=openrc
        elif [ "$1" = --linux-service-limiter-tests ]; then
            LINUX_RECEIVER_PROFILE=limiter
        elif [ "$1" = --linux-service-owner-access-tests ]; then
            LINUX_RECEIVER_PROFILE=owner-access
        elif [ "$1" = --linux-service-stopped-child-tests ]; then
            LINUX_RECEIVER_PROFILE=stopped-child
        elif [ "$1" = --linux-service-record-cleanup-tests ]; then
            LINUX_RECEIVER_PROFILE=record-cleanup
        elif [ "$1" = --linux-service-recovery-refusal-tests ]; then
            LINUX_RECEIVER_PROFILE=recovery-refusal
        fi
        ANDROID_RUNTIME_PEER_COMMIT=$3
        ANDROID_RUNTIME_PEER_MANIFEST_SHA256=$5
        ;;
    1:--linux-flutter-artifact-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Linux Flutter artifact-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=linux-flutter-artifact-tests
        ;;
    1:--linux-flutter-engine-prepare)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'engine preparation input/run overrides are forbidden' >&2; exit 2; }
        MODE=linux-flutter-engine-prepare
        ;;
    1:--linux-flutter-engine-build)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'engine build input/run overrides are forbidden' >&2; exit 2; }
        MODE=linux-flutter-engine-build
        ;;
    2:--linux-flutter-engine-prepare)
        [ "$2" = --compositor ] && [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] || exit 2
        MODE=linux-flutter-engine-prepare
        ENGINE_COMPOSITOR_ONLY=1
        ;;
    1:--android-frame-tests|1:--x11-display-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android frame-test input/run overrides are forbidden' >&2; exit 2; }
        MODE=${1#--}
        ;;
    2:--x11-display-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'X11 shard input/run overrides are forbidden' >&2; exit 2; }
        MODE=x11-display-tests
        case "$2" in
            --clipboard-listener) X11_CLIPBOARD_ONLY=1 ;;
            --key-input) X11_KEY_INPUT_ONLY=1 ;;
            --focus) X11_FOCUS_ONLY=1 ;;
            --capture-mapping) X11_CAPTURE_MAPPING_ONLY=1 ;;
            --capture-auth) X11_CAPTURE_AUTH_ONLY=1 ;;
            --contexts) X11_CONTEXTS_ONLY=1 ;;
            --monitor-topology) X11_MONITOR_TOPOLOGY_ONLY=1 ;;
            --cursor-image) X11_CURSOR_IMAGE_ONLY=1 ;;
            *) echo 'unknown X11 shard' >&2; exit 2 ;;
        esac
        ;;
    1:--android-peer-build|1:--linux-service-build|1:--linux-service-artifact-build|1:--linux-server-limiter-tests)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android peer-build input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-peer-build
        if [ "$1" != --android-peer-build ]; then
            PEER_BUILD_PROFILE=bounded
        fi
        if [ "$1" = --linux-server-limiter-tests ]; then
            SERVER_GUESS_LIMITER=1
        elif [ "$1" = --linux-service-artifact-build ]; then
            SERVICE_ARTIFACT_ONLY=1
        fi
        ;;
    1:--cm-file-replay|2:--cm-file-replay)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'CM file replay input/run overrides are forbidden' >&2; exit 2; }
        MODE=cm-file-replay
        if [ "$#" -eq 2 ]; then
            [ "$2" = --directory-download ] || exit 2
            CM_DIRECTORY_DOWNLOAD=1
        fi
        ;;
    1:--android-emulator-boot)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android emulator boot input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-emulator-boot
        ;;
    2:--android-emulator-boot)
        [ "$2" = --storage-key-tests ] || exit 2
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] || exit 2
        MODE=android-emulator-boot
        ANDROID_STORAGE_TESTS=1
        ;;
    1:--android-emulator-app)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android emulator app input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-emulator-app
        ;;
    9:--android-emulator-runtime)
        [ "$2" = --artifact-commit ] && [ "$4" = --apk-sha256 ] \
            && [ "$6" = --test-apk-sha256 ] && [ "$8" = --scenario ] \
            || { echo 'invalid Android emulator runtime argument order' >&2; exit 2; }
        { [ "$9" = recents ] || [ "$9" = backup-transfer ]; } \
            || { echo 'this Android replay requires a peer commit and manifest digest' >&2; exit 2; }
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android emulator runtime input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-emulator-runtime
        ANDROID_RUNTIME_ARTIFACT_COMMIT=$3
        ANDROID_RUNTIME_APK_SHA256=$5
        ANDROID_TEST_APK_SHA256=$7
        ANDROID_RUNTIME_SCENARIO=$9
        ;;
    13:--android-emulator-runtime|14:--android-emulator-runtime)
        [ "$2" = --artifact-commit ] && [ "$4" = --apk-sha256 ] \
            && [ "$6" = --test-apk-sha256 ] && [ "$8" = --scenario ] \
            && { [ "$9" = peer-lifecycle ] || [ "$9" = controlled-cm ] || [ "$9" = storage-reload ]; } \
            && [ "${10}" = --peer-commit ] && [ "${12}" = --peer-manifest-sha256 ] \
            || { echo 'invalid Android peer replay argument order' >&2; exit 2; }
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Android emulator runtime input/run overrides are forbidden' >&2; exit 2; }
        MODE=android-emulator-runtime
        ANDROID_RUNTIME_ARTIFACT_COMMIT=$3
        ANDROID_RUNTIME_APK_SHA256=$5
        ANDROID_TEST_APK_SHA256=$7
        ANDROID_RUNTIME_SCENARIO=$9
        ANDROID_RUNTIME_PEER_COMMIT=${11}
        ANDROID_RUNTIME_PEER_MANIFEST_SHA256=${13}
        if [ "$#" -eq 14 ]; then
            { [ "${14}" = --soak ] || [ "${14}" = --network-impairment ] || [ "${14}" = --network-congestion ] || [ "${14}" = --input-latency ] || [ "${14}" = --input-recovery ]; } && [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] || exit 2
            ANDROID_RUNTIME_EXTENSION=${14}
        fi
        ;;
    1:--apple-conform)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Apple conformance input/run overrides are forbidden' >&2; exit 2; }
        MODE=apple-conform
        ;;
    2:--apple-conform)
        [[ "$2" = --cursor-compile || "$2" = --file-mode-compile ]] \
            && [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'invalid focused Apple compile arguments or overrides' >&2; exit 2; }
        MODE=apple-conform
        if [ "$2" = --cursor-compile ]; then
            APPLE_CURSOR_ONLY=1
        else
            APPLE_FILE_MODE_ONLY=1
        fi
        ;;
    1:--dart-audit)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused Dart-audit input/run overrides are forbidden' >&2; exit 2; }
        MODE=dart-audit
        ;;
    1:--rust-audit)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] \
            && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'focused Rust-audit input/run overrides are forbidden' >&2; exit 2; }
        MODE=rust-audit
        ;;
    11:--linux-flutter-app-replay|12:--linux-flutter-app-replay)
        if [ "$#" -eq 12 ]; then
            case "${12}" in
                --installed-settings) FLUTTER_INSTALLED_SETTINGS=1 ;;
                --installed-settings-uncertain) FLUTTER_INSTALLED_SETTINGS=2 ;;
                --installed-settings-admin-failure) FLUTTER_INSTALLED_SETTINGS=3 ;;
                --installed-settings-graphical) FLUTTER_INSTALLED_SETTINGS=4 ;;
                --installed-settings-concurrent-stop) FLUTTER_INSTALLED_SETTINGS=5 ;;
                --debian-candidate-package) FLUTTER_INSTALLED_SETTINGS=6 ;;
                --debian-candidate-install) FLUTTER_INSTALLED_SETTINGS=7 ;;
                --debian-candidate-upgrade) FLUTTER_INSTALLED_SETTINGS=8 ;;
                --debian-candidate-conffiles) FLUTTER_INSTALLED_SETTINGS=9 ;;
                --installed-camera) FLUTTER_INSTALLED_SETTINGS=10 ;;
                --installed-camera-busy) FLUTTER_INSTALLED_SETTINGS=11 ;;
                --installed-remote) FLUTTER_INSTALLED_SETTINGS=12 ;;
                --installed-remote-network) FLUTTER_INSTALLED_SETTINGS=13 ;;
                --installed-remote-loss) FLUTTER_INSTALLED_SETTINGS=14 ;;
                --installed-remote-congestion) FLUTTER_INSTALLED_SETTINGS=15 ;;
                --installed-remote-backoff) FLUTTER_INSTALLED_SETTINGS=16 ;;
                --installed-remote-input-recovery) FLUTTER_INSTALLED_SETTINGS=17 ;;
                --installed-remote-input-loss) FLUTTER_INSTALLED_SETTINGS=18 ;;
                --installed-remote-input-congestion) FLUTTER_INSTALLED_SETTINGS=19 ;;
                --installed-remote-input-soak) FLUTTER_INSTALLED_SETTINGS=20 ;;
                --installed-remote-input-congestion-soak) FLUTTER_INSTALLED_SETTINGS=21 ;;
                --installed-remote-input-animation) FLUTTER_INSTALLED_SETTINGS=22 ;;
                --installed-remote-input-animation-congestion) FLUTTER_INSTALLED_SETTINGS=23 ;;
                --installed-remote-expired) FLUTTER_INSTALLED_SETTINGS=24 ;;
                --installed-remote-expired-heaptrack) FLUTTER_INSTALLED_SETTINGS=24; FLUTTER_HEAPTRACK=1 ;;
                --installed-remote-expired-allocator) FLUTTER_INSTALLED_SETTINGS=24; FLUTTER_ALLOCATOR=1 ;;
                --viewer-suspend) FLUTTER_VIEWER_SUSPEND=1 ;;
                --network-impairment) FLUTTER_NETWORK_IMPAIRMENT=1 ;;
                --network-loss) FLUTTER_NETWORK_IMPAIRMENT=2 ;;
                --network-congestion) FLUTTER_NETWORK_IMPAIRMENT=3 ;;
                --input-recovery) FLUTTER_NETWORK_IMPAIRMENT=4 ;;
                --input-loss) FLUTTER_NETWORK_IMPAIRMENT=5 ;;
                --input-congestion) FLUTTER_NETWORK_IMPAIRMENT=6 ;;
                --congestion-soak) FLUTTER_NETWORK_IMPAIRMENT=7 ;;
                --input-congestion-soak) FLUTTER_NETWORK_IMPAIRMENT=8 ;;
                --clipboard-text) FLUTTER_CLIPBOARD_TEXT=1 ;;
                --clipboard-images) FLUTTER_CLIPBOARD_TEXT=2 ;;
                --keyboard-input) FLUTTER_KEYBOARD_INPUT=1 ;;
                --keyboard-retirement) FLUTTER_KEYBOARD_INPUT=2 ;;
                --keyboard-modes) FLUTTER_KEYBOARD_INPUT=3 ;;
                --keyboard-restart) FLUTTER_KEYBOARD_INPUT=6 ;;
                --keyboard-save-failure) FLUTTER_KEYBOARD_INPUT=7 ;;
                --keyboard-translate) FLUTTER_KEYBOARD_INPUT=8 ;;
                --keyboard-repeat) FLUTTER_KEYBOARD_INPUT=9 ;;
                --view-only) FLUTTER_KEYBOARD_INPUT=4 ;;
                --view-only-save-failure) FLUTTER_KEYBOARD_INPUT=5 ;;
                --mouse-input) FLUTTER_MOUSE_INPUT=1 ;;
                --mouse-retirement) FLUTTER_MOUSE_INPUT=2 ;;
                --screenshot-save) FLUTTER_SCREENSHOT_SAVE=1 ;;
                --recording-directory) FLUTTER_RECORDING_DIRECTORY=1 ;;
                --incoming-recording) FLUTTER_RECORDING_DIRECTORY=2 ;;
                --view-scaling) FLUTTER_VIEW_SCALING=1 ;;
                --image-quality) FLUTTER_IMAGE_QUALITY=1 ;;
                --quality-restart) FLUTTER_QUALITY_RESTART=1 ;;
                --image-quality-save-failure) FLUTTER_IMAGE_QUALITY_SAVE_FAILURE=1 ;;
                --audio-mute) FLUTTER_AUDIO_MUTE=1 ;;
                --session-close) FLUTTER_SESSION_CLOSE=1 ;;
                --monitor-switch) FLUTTER_MONITOR_SWITCH=1 ;;
                --recent-search) FLUTTER_RECENT_SEARCH=1 ;;
                --account-stores) FLUTTER_ACCOUNT_STORES=1 ;;
                --native-components) FLUTTER_NATIVE_COMPONENTS=1 ;;
                --monitor-burst) FLUTTER_MONITOR_SWITCH=2 ;;
                --wake-lock) FLUTTER_SESSION_CLOSE=3 ;;
                --background-close) FLUTTER_SESSION_CLOSE=2 ;;
                --theme-restart) FLUTTER_THEME_RESTART=1 ;;
                --language-restart) FLUTTER_LANGUAGE_RESTART=1 ;;
                --language-direction) FLUTTER_LANGUAGE_RESTART=2 ;;
                --theme-appearance) FLUTTER_THEME_APPEARANCE=1 ;;
                --theme-save-failure) FLUTTER_THEME_SAVE_FAILURE=1 ;;
                --viewer-isolation) FLUTTER_VIEWER_ISOLATION=1 ;;
                --camera-unavailable) FLUTTER_CAMERA_UNAVAILABLE=1 ;;
                --camera-shared) FLUTTER_CAMERA_SHARED=1 ;;
                --camera-busy) FLUTTER_CAMERA_BUSY=1 ;;
                --viewer-soak) FLUTTER_VIEWER_SOAK=1 ;;
                --input-latency) FLUTTER_INPUT_LATENCY=1 ;;
                --input-soak) FLUTTER_INPUT_SOAK=1 ;;
                --credential-restart) FLUTTER_CREDENTIAL_RESTART=1 ;;
                --credential-rotation) FLUTTER_CREDENTIAL_RESTART=2 ;;
                --credential-forget) FLUTTER_CREDENTIAL_RESTART=3 ;;
                --credential-menu) FLUTTER_CREDENTIAL_RESTART=4 ;;
                --credential-menu-accessible) FLUTTER_CREDENTIAL_RESTART=5 ;;
                --credential-retry) FLUTTER_CREDENTIAL_RESTART=6 ;;
                *) exit 2 ;;
            esac
        fi
        [ "$2" = --app-commit ] && [ "$4" = --app-manifest-sha256 ] \
            && [[ "$3" =~ ^[0-9a-f]{40}$ ]] && [[ "$5" =~ ^[0-9a-f]{64}$ ]] \
            || { echo 'Linux Flutter replay requires an exact app commit and manifest digest' >&2; exit 2; }
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Linux Flutter replay input/run overrides are forbidden' >&2; exit 2; }
        MODE=flutter-peer-presentation
        FLUTTER_PEER_CANDIDATE=1
        FLUTTER_APP_REPLAY=1
        FLUTTER_APP_COMMIT=$3
        FLUTTER_APP_EXPECTED_MANIFEST_SHA256=$5
        [ "$6" = --engine-commit ] && [ "$8" = --engine-archive-sha256 ] \
            && [ "${10}" = --engine-manifest-sha256 ] || exit 2
        FLUTTER_APP_ENGINE_COMMIT=$7
        FLUTTER_APP_ENGINE_ARCHIVE_SHA256=$9
        FLUTTER_APP_ENGINE_MANIFEST_SHA256=${11}
        ;;
    7:--linux-flutter-app-build)
        [ -z "${VERIFIER_VM_INPUT_ROOT+x}" ] && [ -z "${VERIFIER_VM_RUN_ROOT+x}" ] \
            || { echo 'Linux Flutter app-build input/run overrides are forbidden' >&2; exit 2; }
        MODE=flutter-peer-presentation
        FLUTTER_PEER_CANDIDATE=1
        FLUTTER_APP_BUILD_ONLY=1
        [ "$2" = --engine-commit ] && [ "$4" = --engine-archive-sha256 ] \
            && [ "$6" = --engine-manifest-sha256 ] || exit 2
        FLUTTER_APP_ENGINE_COMMIT=$3
        FLUTTER_APP_ENGINE_ARCHIVE_SHA256=$5
        FLUTTER_APP_ENGINE_MANIFEST_SHA256=$7
        ;;
    9:--debian-systemd-lifecycle)
        [ "$2" = --release-deb ] && [ "$4" = --sha256 ] \
            && [ "$6" = --commit ] && [ "$8" = --devcheck-archive ] \
            || { echo 'invalid Debian systemd lifecycle argument order' >&2; exit 2; }
        MODE=debian-systemd-lifecycle
        LIFECYCLE_ARTIFACT=$3
        LIFECYCLE_ARTIFACT_SHA256=$5
        LIFECYCLE_COMMIT=$7
        DEV_CHECK_ARCHIVE=$9
        [ -n "${VERIFIER_VM_INPUT_ROOT:-}" ] \
            && [ -n "${VERIFIER_VM_RUN_ROOT:-}" ] \
            || { echo 'Debian systemd lifecycle requires private VM input and run roots' >&2; exit 2; }
        ;;
    *)
        printf 'Original offline engine setup: %s --linux-flutter-engine-prepare\n' "${0##*/}" >&2
        printf 'Explicit offline engine integration build: %s --linux-flutter-engine-build\n' "${0##*/}" >&2
        printf 'Source-bound Linux app producer: %s --linux-flutter-app-build --engine-commit COMMIT --engine-archive-sha256 SHA256 --engine-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Source-bound Linux app replay: %s --linux-flutter-app-replay --app-commit COMMIT --app-manifest-sha256 SHA256 --engine-commit COMMIT --engine-archive-sha256 SHA256 --engine-manifest-sha256 SHA256 [--viewer-suspend|--viewer-isolation|--viewer-soak|--congestion-soak|--input-latency|--input-recovery|--input-loss|--input-congestion|--input-soak|--input-congestion-soak|--network-impairment|--network-loss|--network-congestion|--clipboard-text|--clipboard-images|--keyboard-input|--keyboard-modes|--view-only|--view-only-save-failure|--keyboard-retirement|--mouse-input|--mouse-retirement|--screenshot-save|--recording-directory|--view-scaling|--session-close|--wake-lock|--background-close|--theme-restart|--theme-appearance|--theme-save-failure|--credential-retry|--credential-restart|--credential-rotation|--credential-forget|--credential-menu|--credential-menu-accessible]\n' "${0##*/}" >&2
        printf 'Focused native Docker log-lifetime check: %s --android-runtime-log-tests\n' "${0##*/}" >&2
        printf 'PE artifact canonicalization checks: %s --pe-canonicalizer-tests\n' "${0##*/}" >&2
        printf 'Windows service-result file checks: %s --windows-service-result-tests\n' "${0##*/}" >&2
        printf 'Focused archive transaction fixtures: %s --fixed-archive-tests\n' "${0##*/}" >&2
        printf 'Focused Debian authorization dependency tests: %s --debian-polkit-tests\n' "${0##*/}" >&2
        printf 'Compiled Debian archive integration tests: %s --debian-package-tests\n' "${0##*/}" >&2
        printf 'Patched libyuv port against its pinned source, x64 GCC 8: %s --libyuv-port-tests\n' "${0##*/}" >&2
        printf 'Native Linux launcher tests: %s --linux-launcher-tests\n' "${0##*/}" >&2
        printf 'Native Debian maintainer remove/purge regression: %s --debian-maintainer-tests\n' "${0##*/}" >&2
        printf 'Real VM boot from a private read-only base copy: %s --base-readonly-test\n' "${0##*/}" >&2
        printf 'Focused native Linux app-capsule check: %s --linux-flutter-artifact-tests\n' "${0##*/}" >&2
        printf 'Focused native framebuffer check: %s --android-frame-tests\n' "${0##*/}" >&2
        printf 'Quality presets: use --image-quality, --quality-restart or --image-quality-save-failure with the source-bound Linux app replay arguments above.\n' >&2
        printf 'Keyboard restoration: use --keyboard-restart with the source-bound Linux app replay arguments above.\n' >&2
        printf 'Keyboard save refusal/retry: use --keyboard-save-failure with the source-bound Linux app replay arguments above.\n' >&2
        printf 'Translate keyboard mode: use --keyboard-translate with the source-bound Linux app replay arguments above.\n' >&2
        printf 'Held-key repeat: use --keyboard-repeat with the source-bound Linux app replay arguments above.\n' >&2
        printf 'Active-session Mute persistence and save refusal: use --audio-mute with the source-bound Linux app replay arguments above.\n' >&2
        printf 'Native language selection across viewer restarts: use --language-restart with the source-bound Linux app replay arguments above.\n' >&2
        printf 'Native Hebrew language direction: use --language-direction with the source-bound Linux app replay arguments above.\n' >&2
        printf 'Native camera refusal and subsequent Remote control: use --camera-unavailable with the source-bound Linux app replay arguments above.\n' >&2
        printf 'Focused production X11 enumeration/capture check: %s --x11-display-tests\n' "${0##*/}" >&2
        printf 'Focused macOS cursor adapter compilation: %s --apple-conform --cursor-compile\n' "${0##*/}" >&2
        printf 'Focused macOS file-mode compilation: %s --apple-conform --file-mode-compile\n' "${0##*/}" >&2
        printf 'Current-source CM file replay: %s --cm-file-replay [--directory-download]\n' "${0##*/}" >&2
        printf 'Current-source native server limiter: %s --linux-server-limiter-tests\n' "${0##*/}" >&2
        printf 'Focused production frame-queue runtime: %s --flutter-model-tests --frame-queue\n' "${0##*/}" >&2
        printf 'Focused direct-address validation: %s --flutter-model-tests --direct-address\n' "${0##*/}" >&2
        printf 'Focused password keyboard policy: %s --flutter-model-tests --password-fields\n' "${0##*/}" >&2
        printf 'Focused RDP-sharing UI lifetime: %s --flutter-model-tests --share-rdp\n' "${0##*/}" >&2
        printf 'Focused connection password input: %s --flutter-model-tests --connect-password\n' "${0##*/}" >&2
        printf 'Focused credential dialog lifetime: %s --flutter-model-tests --credential-dialog\n' "${0##*/}" >&2
        printf 'Focused terminal output and model lifetime: %s --flutter-model-tests --terminal-output\n' "${0##*/}" >&2
        printf 'Rendered settings navigation: %s --flutter-model-tests --settings-navigation\n' "${0##*/}" >&2
        printf 'Rendered CM duration: %s --flutter-model-tests --cm-duration\n' "${0##*/}" >&2
        printf 'Rendered settings sidebar: %s --flutter-model-tests --settings-sidebar\n' "${0##*/}" >&2
        printf 'Mobile Settings build date: %s --flutter-model-tests --mobile-build-date\n' "${0##*/}" >&2
        printf 'Rendered desktop theme and settings controls: %s --flutter-model-tests --desktop-theme\n' "${0##*/}" >&2
        printf 'Focused desktop window error replies: %s --flutter-model-tests --window-dispatch\n' "${0##*/}" >&2
        printf 'Focused status refresh retirement: %s --flutter-model-tests --status-refresh\n' "${0##*/}" >&2
        printf 'Rendered menu button accessibility: %s --flutter-model-tests --menu-button\n' "${0##*/}" >&2
        printf 'Rendered help button layout: %s --flutter-model-tests --help-button\n' "${0##*/}" >&2
        printf 'Rendered keyboard layout choices: %s --flutter-model-tests --keyboard-layout\n' "${0##*/}" >&2
        printf 'Saved-credential badge accessibility: %s --flutter-model-tests --credential-badge\n' "${0##*/}" >&2
        printf 'Rendered tap-and-hold drag: %s --flutter-model-tests --hold-drag\n' "${0##*/}" >&2
        printf 'Rendered filename accessibility: %s --flutter-model-tests --path-labels\n' "${0##*/}" >&2
        printf 'Rendered settings checkbox accessibility: %s --flutter-model-tests --setting-checkbox\n' "${0##*/}" >&2
        printf 'Rendered file-column divider dragging: %s --flutter-model-tests --draggable-divider\n' "${0##*/}" >&2
        printf 'Rendered list-search focus lifetime: %s --flutter-model-tests --list-search\n' "${0##*/}" >&2
        printf 'Rendered peer-search focus lifetime: %s --flutter-model-tests --peer-search\n' "${0##*/}" >&2
        printf 'Rendered connection-tab selection: %s --flutter-model-tests --tab-selection\n' "${0##*/}" >&2
        printf 'Focused peer decode privacy: %s --flutter-model-tests --peer-data\n' "${0##*/}" >&2
        printf 'Focused file progress privacy: %s --flutter-model-tests --file-progress\n' "${0##*/}" >&2
        printf 'Focused reconnect timer and countdown: %s --flutter-model-tests --reconnect\n' "${0##*/}" >&2
        printf 'Focused combo-box controls: %s --flutter-model-tests --combo-box\n' "${0##*/}" >&2
        printf 'Focused image-quality controls: %s --flutter-model-tests --image-quality\n' "${0##*/}" >&2
        printf 'Focused custom scale controls: %s --flutter-model-tests --custom-scale\n' "${0##*/}" >&2
        printf 'Focused trackpad speed accessibility: %s --flutter-model-tests --trackpad-speed\n' "${0##*/}" >&2
        printf 'Focused virtual mouse buttons lifetime: %s --flutter-model-tests --virtual-mouse-buttons\n' "${0##*/}" >&2
        printf 'Focused virtual joystick lifetime: %s --flutter-model-tests --virtual-joystick\n' "${0##*/}" >&2
        printf 'Focused floating position loading: %s --flutter-model-tests --floating-position\n' "${0##*/}" >&2
        printf 'Focused screenshot Save As errors: %s --flutter-model-tests --screenshot-save\n' "${0##*/}" >&2
        printf 'Focused clipboard keystroke admission: %s --flutter-model-tests --clipboard-keystrokes\n' "${0##*/}" >&2
        printf 'Focused file-manager keyboard search: %s --flutter-model-tests --file-search\n' "${0##*/}" >&2
        printf 'Rendered file-column geometry: %s --flutter-model-tests --file-columns\n' "${0##*/}" >&2
        printf 'Focused file-navigation sorting: %s --flutter-model-tests --file-navigation\n' "${0##*/}" >&2
        printf 'Focused modifier release bookkeeping: %s --flutter-model-tests --modifier-release\n' "${0##*/}" >&2
        printf 'Focused directory-ordering publication and home correlation: %s --flutter-model-tests --directory-ordering\n' "${0##*/}" >&2
        printf 'Installed Linux authorization deadline: %s --linux-service-authorization-timeout-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed Linux admitted requester exit: %s --linux-service-committed-requester-exit-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed-layout OpenRC lifecycle: %s --linux-service-openrc-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed-service limiter recovery: %s --linux-service-limiter-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed service while another account floods its sockets, with sudo in the terminal: %s --linux-service-owner-access-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed Linux IPC startup: %s --linux-service-startup-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Bounded Linux service artifacts (compile only): %s --linux-service-artifact-build\n' "${0##*/}" >&2
        printf 'Installed Linux live IPC preservation: %s --linux-service-incumbent-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed Linux non-socket IPC preservation: %s --linux-service-collision-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed Linux exclusive supervisor ownership: %s --linux-service-exclusive-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed Linux desktop supervisor ownership: %s --linux-service-desktop-exclusive-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed Linux automatic crash recovery: %s --linux-service-crash-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed Linux child crash recovery: %s --linux-service-child-crash-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed Linux stopped-child shutdown: %s --linux-service-stopped-child-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Linux manual supervisor parent-death cleanup: %s --linux-service-parent-death-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Linux desktop session handoff: %s --linux-service-handoff-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Installed Linux post-reap record cleanup: %s --linux-service-record-cleanup-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Linux live-record recovery refusal: %s --linux-service-recovery-refusal-tests --peer-commit COMMIT --peer-manifest-sha256 SHA256\n' "${0##*/}" >&2
        printf 'Exact CM read-tick ownership: %s --cm-read-tick-tests\n' "${0##*/}" >&2
        printf 'Native CM transfer outcome logs: %s --cm-file-log-tests\n' "${0##*/}" >&2
        printf 'Native CM connection duration: %s --cm-duration-tests\n' "${0##*/}" >&2
        printf 'Native inactivity timeout bounds: %s --idle-timeout-tests\n' "${0##*/}" >&2
        printf 'Blocked-worker owner transitions: %s --android-client-drain-tests\n' "${0##*/}" >&2
        printf 'Send digest/read admission and terminal retirement: %s --file-send-digest-tests\n' "${0##*/}" >&2
        printf 'Direct sender terminal logs: %s --file-send-log-tests\n' "${0##*/}" >&2
        printf 'File metadata admission/finality: %s --file-metadata-tests\n' "${0##*/}" >&2
        printf 'TCP writer retirement: %s --writer-retirement-tests\n' "${0##*/}" >&2
        printf 'Optimized peer version arithmetic: %s --version-number-tests\n' "${0##*/}" >&2
        printf 'Unicode 15.1 NFC conformance: %s --nfc-conformance-tests\n' "${0##*/}" >&2
        printf 'Independent password derivation: %s --prs-derivation-tests\n' "${0##*/}" >&2
        printf 'Source limiter admission and real-time recovery: %s --guess-limiter-tests\n' "${0##*/}" >&2
        printf 'Buffered TCP key transition: %s --tcp-key-transition-tests\n' "${0##*/}" >&2
        printf 'Shared and file-block decompression: %s --compression-tests\n' "${0##*/}" >&2
        printf 'Ordinary option persistence: %s --config-options-tests [--service-root]\n' "${0##*/}" >&2
        printf 'File log rotation and retention: %s --file-logging-tests\n' "${0##*/}" >&2
        printf 'Generated protobuf parser limits: %s --protobuf-parser-tests\n' "${0##*/}" >&2
        printf 'Focused production clipboard tests: %s --android-rust-lifecycle-tests --clipboard\n' "${0##*/}" >&2
        printf 'Focused installer encoder/decoder tests: %s --installer-package-tests\n' "${0##*/}" >&2
        printf 'Windows service IPC framing (Linux component): %s --windows-service-protocol-tests\n' "${0##*/}" >&2
        printf 'Closed main-IPC config query keys: %s --main-config-key-tests\n' "${0##*/}" >&2
        printf 'Optimized PAKE primitive timing: %s --pake-timing-tests\n' "${0##*/}" >&2
        printf 'PAKE backend comparison: %s --pake-backend-{default,serial}-tests\n' "${0##*/}" >&2
        printf 'PAKE secret encoding allocations: %s --pake-allocation-tests\n' "${0##*/}" >&2
        printf 'Production translation and locale selection: %s --language-selection-tests\n' "${0##*/}" >&2
        printf 'Windows pointer arithmetic (Linux component): %s --windows-pointer-tests\n' "${0##*/}" >&2
        printf 'Type check, on Linux, of the Rust code that the features and target of the Windows release select: %s --windows-rust-check\n' "${0##*/}" >&2
        printf 'Focused whiteboard presentation state tests: %s --android-rust-lifecycle-tests --whiteboard-presentation\n' "${0##*/}" >&2
        printf 'Focused whiteboard client state tests: %s --android-rust-lifecycle-tests --whiteboard-client\n' "${0##*/}" >&2
        printf 'Native Linux whiteboard display ownership: %s --android-rust-lifecycle-tests --whiteboard-display-lifetime\n' "${0##*/}" >&2
        printf 'Native Linux whiteboard CLI/helper lifetime: %s --android-rust-lifecycle-tests --whiteboard-helper-lifetime\n' "${0##*/}" >&2
        printf 'Native Linux keyboard restriction: %s --android-rust-lifecycle-tests --input-revocation\n' "${0##*/}" >&2
        printf 'Native Linux physical-key teardown: %s --android-rust-lifecycle-tests --input-release\n' "${0##*/}" >&2
        printf 'Native Linux input-worker/global lifetime: %s --android-rust-lifecycle-tests --input-lifetime\n' "${0##*/}" >&2
        printf 'Native Linux logind session selection: %s --linux-logind-tests\n' "${0##*/}" >&2
        printf 'usage: %s [--hbb-common-fs | --cpace-recovery-tests | --linux-pa-authority-tests | --linux-service-uid-tests | --android-rust-lifecycle-tests | --android-rust-target-check | --flutter-model-tests | --android-owner-tests | --android-execution-probe | --android-peer-build | --android-emulator-boot | --android-emulator-app | --android-emulator-runtime --artifact-commit COMMIT --apk-sha256 SHA256 --test-apk-sha256 SHA256 --scenario recents | --android-emulator-runtime --artifact-commit COMMIT --apk-sha256 SHA256 --test-apk-sha256 SHA256 --scenario {peer-lifecycle|controlled-cm|storage-reload} --peer-commit COMMIT --peer-manifest-sha256 SHA256 | --apple-conform | --linux-flutter-app-build | --linux-flutter-app-replay --app-commit COMMIT --app-manifest-sha256 SHA256 | --dart-audit | --rust-audit | --debian-systemd-lifecycle --release-deb ABSOLUTE_DEB --sha256 SHA256 --commit COMMIT --devcheck-archive ABSOLUTE_ARCH]\n' "${0##*/}" >&2
        exit 2
        ;;
esac
readonly FLUTTER_APP_REPLAY FLUTTER_APP_COMMIT FLUTTER_APP_EXPECTED_MANIFEST_SHA256 FLUTTER_VIEWER_SUSPEND
readonly FLUTTER_NETWORK_IMPAIRMENT
readonly FLUTTER_INSTALLED_SETTINGS
readonly FLUTTER_HEAPTRACK
readonly FLUTTER_ALLOCATOR
readonly FLUTTER_CLIPBOARD_TEXT
readonly FLUTTER_KEYBOARD_INPUT
readonly FLUTTER_MOUSE_INPUT
readonly FLUTTER_SCREENSHOT_SAVE
readonly FLUTTER_RECORDING_DIRECTORY
readonly FLUTTER_VIEW_SCALING
readonly FLUTTER_SESSION_CLOSE
readonly FLUTTER_MONITOR_SWITCH
readonly FLUTTER_RECENT_SEARCH
readonly FLUTTER_IMAGE_QUALITY
readonly FLUTTER_IMAGE_QUALITY_SAVE_FAILURE
readonly FLUTTER_AUDIO_MUTE
readonly FLUTTER_THEME_RESTART
readonly FLUTTER_LANGUAGE_RESTART
readonly FLUTTER_QUALITY_RESTART
readonly FLUTTER_THEME_APPEARANCE
readonly FLUTTER_THEME_SAVE_FAILURE
readonly FLUTTER_VIEWER_ISOLATION
readonly FLUTTER_CAMERA_UNAVAILABLE FLUTTER_CAMERA_SHARED FLUTTER_CAMERA_BUSY
readonly FLUTTER_CAMERA_NATIVE=$((FLUTTER_CAMERA_SHARED + FLUTTER_CAMERA_BUSY + (FLUTTER_INSTALLED_SETTINGS == 10 || FLUTTER_INSTALLED_SETTINGS == 11)))
readonly FLUTTER_VIEWER_SOAK
readonly FLUTTER_INPUT_LATENCY
readonly FLUTTER_INPUT_SOAK
readonly FLUTTER_CREDENTIAL_RESTART
readonly FLUTTER_TEST_PROFILE
readonly RUST_TEST_PROFILE NAMED_TEST_ARGUMENTS NAMED_TEST_GROUPS
readonly FLUTTER_APP_ENGINE_COMMIT FLUTTER_APP_ENGINE_ARCHIVE_SHA256 FLUTTER_APP_ENGINE_MANIFEST_SHA256
FLUTTER_SETTINGS_TEST_COUNT=94
if [ "$FLUTTER_TEST_PROFILE" = desktop-theme ]; then
    FLUTTER_SETTINGS_TEST_COUNT=56
elif [ "$FLUTTER_TEST_PROFILE" = settings-sidebar ]; then
    FLUTTER_SETTINGS_TEST_COUNT=6
elif [ "$FLUTTER_TEST_PROFILE" = recording-directory ]; then
    FLUTTER_SETTINGS_TEST_COUNT=4
elif [ "$FLUTTER_TEST_PROFILE" = mobile-build-date ]; then
    FLUTTER_SETTINGS_TEST_COUNT=8
fi
if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ] || [ "$FLUTTER_APP_REPLAY" -eq 1 ]; then
    [[ "$FLUTTER_APP_ENGINE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        && [[ "$FLUTTER_APP_ENGINE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        && [[ "$FLUTTER_APP_ENGINE_MANIFEST_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || { echo 'Linux Flutter app requires independent engine identities' >&2; exit 2; }
fi
readonly MODE LIFECYCLE_ARTIFACT LIFECYCLE_ARTIFACT_SHA256 LIFECYCLE_COMMIT \
    DEV_CHECK_ARCHIVE FLUTTER_PEER_CANDIDATE FLUTTER_APP_BUILD_ONLY ANDROID_RUNTIME_ARTIFACT_COMMIT \
    ANDROID_RUNTIME_APK_SHA256 ANDROID_RUNTIME_SCENARIO \
    ANDROID_RUNTIME_PEER_COMMIT ANDROID_RUNTIME_PEER_MANIFEST_SHA256
readonly BASE_READONLY_TEST
readonly ANDROID_STORAGE_TESTS
readonly INPUT_ROOT="${VERIFIER_VM_INPUT_ROOT:-$PROJECT_STORAGE/.harness-state/verifier-vm}"
readonly IMAGE_NAME="debian-12-genericcloud-amd64-${DEBIAN_SYSTEMD_SMOKE_IMAGE_BUILD}.qcow2"
readonly DOCKER_BUNDLE="$INPUT_ROOT/docker-${VERIFIER_VM_DOCKER_VERSION}.tgz"
readonly GIT_PACKAGE="$INPUT_ROOT/git_${VERIFIER_VM_GIT_PACKAGE_FILENAME_VERSION}_amd64.deb"
readonly VIRTIOFSD_PACKAGE="$INPUT_ROOT/virtiofsd_${VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION}_amd64.deb"
readonly VIRTIOFSD_LAUNCHER="$SCRIPT_DIR/launch-landlocked-virtiofsd.py"
readonly ONLINE_INPUTS="$PROJECT_STORAGE/online/inputs"
readonly ANDROID_EMULATOR_CANDIDATE_ROOT="$PROJECT_STORAGE/online/candidates/android-emulator"
readonly ANDROID_EMULATOR_ARCHIVE="$ANDROID_EMULATOR_CANDIDATE_ROOT/emulator-linux_x64-${ANDROID_EMULATOR_ARCHIVE_BUILD}.zip"
readonly ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE="$ANDROID_EMULATOR_CANDIDATE_ROOT/x86_64-${ANDROID_EMULATOR_SYSTEM_IMAGE_API}_r${ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE_REVISION}.zip"
readonly ANDROID_EMULATOR_ADB="$ONLINE_INPUTS/android-sdk/platform-tools/adb"
readonly ANDROID_EMULATOR_X86_STD="$ANDROID_EMULATOR_CANDIDATE_ROOT/rust-std-1.75-x86_64-linux-android.tar.xz"
readonly ANDROID_EMULATOR_X86_VCPKG="$ANDROID_EMULATOR_CANDIDATE_ROOT/vcpkg/installed/x64-android"
readonly ANDROID_EMULATOR_FLUTTER_MAVEN="$ANDROID_EMULATOR_CANDIDATE_ROOT/flutter-maven"
readonly ANDROID_EMULATOR_FLUTTER_EMBEDDING_JAR="$ANDROID_EMULATOR_FLUTTER_MAVEN/flutter_embedding_release-${FLUTTER_ANDROID_MAVEN_VERSION}.jar"
readonly ANDROID_EMULATOR_FLUTTER_EMBEDDING_POM="$ANDROID_EMULATOR_FLUTTER_MAVEN/flutter_embedding_release-${FLUTTER_ANDROID_MAVEN_VERSION}.pom"
readonly ANDROID_EMULATOR_FLUTTER_X86_64_JAR="$ANDROID_EMULATOR_FLUTTER_MAVEN/x86_64_release-${FLUTTER_ANDROID_MAVEN_VERSION}.jar"
readonly ANDROID_EMULATOR_FLUTTER_X86_64_POM="$ANDROID_EMULATOR_FLUTTER_MAVEN/x86_64_release-${FLUTTER_ANDROID_MAVEN_VERSION}.pom"
readonly FLUTTER_PEER_CANDIDATE_ROOT="$PROJECT_STORAGE/online/candidates/flutter-presentation"
readonly FLUTTER_PEER_CANDIDATE_ARCHIVE="$FLUTTER_PEER_CANDIDATE_ROOT/flutter-${FLUTTER_PRESENTATION_CANDIDATE_VERSION}.tar.xz"
readonly FLUTTER_PEER_CANDIDATE_PUB_ROOT="$PROJECT_STORAGE/online/candidates/flutter-plugin-migration"
readonly FLUTTER_PEER_CANDIDATE_PUB_CACHE="$FLUTTER_PEER_CANDIDATE_PUB_ROOT/pub-cache"
readonly RUST_TEST_ARCHIVE="$ONLINE_INPUTS/rust-${RUST_VERSION}.tar.xz"
readonly FLUTTER_TEST_ARCHIVE="$ONLINE_INPUTS/flutter-${FLUTTER_VERSION}.tar.xz"
readonly FLUTTER_MODEL_ARCHIVE="$FLUTTER_PEER_CANDIDATE_ARCHIVE"
readonly FLUTTER_MODEL_PUB_ROOT="$PROJECT_STORAGE/online/candidates/flutter-plugin-migration"
readonly FLUTTER_MODEL_PUB_CACHE="$FLUTTER_MODEL_PUB_ROOT/pub-cache"
readonly LLVM_TEST_ARCHIVE="$ONLINE_INPUTS/llvm-${LLVM_VERSION}.tar.xz"
readonly FRB_CODEGEN="$ONLINE_INPUTS/frb-tool/bin/flutter_rust_bridge_codegen"
readonly PUB_CACHE_ROOT="$ONLINE_INPUTS/pub-cache"
readonly CARGO_VENDOR_ROOT="$ONLINE_INPUTS/cargo-vendor"
readonly CARGO_VENDOR_CONFIG="$ONLINE_INPUTS/cargo-vendor-config.toml"
readonly DEB_BUILDER_ARCHIVE="$ONLINE_INPUTS/build-images/deb-builder.docker.tar.gz"
readonly ANDROID_BUILDER_ARCHIVE="$ONLINE_INPUTS/build-images/android-builder.docker.tar.gz"
readonly DEV_CHECK_IMAGE_ARCHIVE="$ONLINE_INPUTS/verifier-images/devcheck.docker.tar.gz"
readonly PA_RUNTIME_CANDIDATE="$PROJECT_STORAGE/online/candidates/pa-runtime/pa-runtime-candidate.tar.gz"
readonly APPLE_CHECK_IMAGE_ARCHIVE="$ONLINE_INPUTS/verifier-images/apple-check.docker.tar.gz"
readonly DART_AUDIT_IMAGE_ARCHIVE="$ONLINE_INPUTS/verifier-images/dart-audit.docker.tar.gz"
readonly RUST_AUDIT_IMAGE_ARCHIVE="$ONLINE_INPUTS/verifier-images/rust-audit.docker.tar.gz"
FLUTTER_PEER_FLUTTER_VERSION=$FLUTTER_VERSION
FLUTTER_PEER_FLUTTER_ARCHIVE=$FLUTTER_TEST_ARCHIVE
FLUTTER_PEER_FLUTTER_SHA256=$SHA256_FLUTTER_3_24_5
FLUTTER_PEER_FLUTTER_SIZE=$SIZE_FLUTTER_3_24_5
FLUTTER_PEER_TOOLS_MODE=offline-resolved
FLUTTER_PEER_PUB_CACHE_ROOT=$PUB_CACHE_ROOT
SEALED_INPUT_ROOT=$ONLINE_INPUTS
if [ "$FLUTTER_PEER_CANDIDATE" -eq 1 ]; then
    FLUTTER_PEER_FLUTTER_VERSION=$FLUTTER_PRESENTATION_CANDIDATE_VERSION
    FLUTTER_PEER_FLUTTER_ARCHIVE=$FLUTTER_PEER_CANDIDATE_ARCHIVE
    FLUTTER_PEER_FLUTTER_SHA256=$SHA256_FLUTTER_PRESENTATION_CANDIDATE
    FLUTTER_PEER_FLUTTER_SIZE=$SIZE_FLUTTER_PRESENTATION_CANDIDATE
    FLUTTER_PEER_PUB_CACHE_ROOT=$FLUTTER_PEER_CANDIDATE_PUB_CACHE
fi
if [ "$MODE" = flutter-model-tests ] || [ "$MODE" = android-rust-lifecycle-tests ]; then
    SEALED_INPUT_ROOT=$PROJECT_STORAGE/online
elif [ "$MODE" = android-peer-build ]; then
    SEALED_INPUT_ROOT=$ONLINE_INPUTS
elif [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ] \
   || [ "$MODE" = android-emulator-runtime ]; then
    SEALED_INPUT_ROOT=$PROJECT_STORAGE/online
fi
readonly FLUTTER_PEER_FLUTTER_VERSION FLUTTER_PEER_FLUTTER_ARCHIVE \
    FLUTTER_PEER_FLUTTER_SHA256 FLUTTER_PEER_FLUTTER_SIZE \
    FLUTTER_PEER_TOOLS_MODE FLUTTER_PEER_PUB_CACHE_ROOT SEALED_INPUT_ROOT
readonly OUTER_SOURCE="$SCRIPT_DIR/smoke-verifier-vm-authority.sh"
readonly GUEST_SCRIPT="$SCRIPT_DIR/smoke-verifier-vm-authority-guest.sh"
readonly DEBIAN_CONTROL_SOURCE="$REPO_ROOT/build.py"
readonly ENTRY_PREFLIGHT="$SCRIPT_DIR/verify-vm-entry-preflight.sh"
readonly VERIFY_SCRIPT="$SCRIPT_DIR/verify.sh"
readonly VERIFY_RELEASE_SOURCE="$SCRIPT_DIR/verify-release.sh"
readonly RELEASE_PARENT_SOURCE="$SCRIPT_DIR/build-release.sh"
readonly RELEASE_PUBLISHER_SOURCE="$SCRIPT_DIR/publish-github-release.sh"
readonly RELEASE_FINALIZER_SOURCE="$SCRIPT_DIR/finalize-release-set.py"
readonly RELEASE_WORKSPACE_RUNTIME_TEST="$SCRIPT_DIR/verify-release-workspace-runtime.sh"
readonly RUN_ADMISSION_TEST="$SCRIPT_DIR/test-verifier-vm-run-admission.sh"
readonly STORAGE_WATCH_TEST="$SCRIPT_DIR/test-vm-storage-watch.py"
readonly ANDROID_PEER_ARTIFACT_SOURCE="$SCRIPT_DIR/android-peer-artifact.py"
readonly ANDROID_PEER_ARTIFACT_TEST="$SCRIPT_DIR/test-android-peer-artifact.py"
readonly ANDROID_RUNTIME_PROGRESS_TEST="$SCRIPT_DIR/test-android-runtime-progress.py"
readonly LINUX_FLUTTER_ARTIFACT_SOURCE="$SCRIPT_DIR/linux-flutter-artifact.py"
readonly LINUX_FLUTTER_ARTIFACT_TEST="$SCRIPT_DIR/test-linux-flutter-artifact.py"
readonly FORK_VERSION_SOURCE="$SCRIPT_DIR/fork-version.sh"
readonly APPLE_CHECK_SOURCE="$SCRIPT_DIR/apple-conform-check.sh"
readonly APPLE_TOOLCHAIN_RELEASE_SOURCE="$SCRIPT_DIR/apple-toolchain-release.py"
readonly FLUTTER_PEER_SOURCE="$SCRIPT_DIR/smoke-flutter-peer-presentation.sh"
readonly FLUTTER_TOOLS_FINALIZER_SOURCE="$SCRIPT_DIR/finalize-flutter-tools-offline.sh"
readonly VERIFY_SCAN_SOURCE="$SCRIPT_DIR/verify-scan.sh"
readonly FRB_CODEGEN_SOURCE="$SCRIPT_DIR/frb-codegen.sh"
readonly DART_VERIFY_SOURCE="$SCRIPT_DIR/dart-verify.sh"
readonly SMOKE_SERVER_SOURCE="$SCRIPT_DIR/smoke-server.sh"
readonly AUTHORITY_GATE_SOURCES=(
    "$SCRIPT_DIR/verify-main-verifier-authority.py"
    "$SCRIPT_DIR/verify-container-command.sh"
    "$SCRIPT_DIR/online-input-provenance.py"
    "$SCRIPT_DIR/version-metadata-check.sh"
    "$SCRIPT_DIR/flutter-peer-presentation-x11.c"
    "$SCRIPT_DIR/verify-github-automation-authority.py"
    "$SCRIPT_DIR/test-github-automation-authority.py"
    "$SCRIPT_DIR/smoke-flutter-presentation-windows.sh"
    "$REPO_ROOT/src/client.rs"
    "$REPO_ROOT/src/client/io_loop.rs"
    "$REPO_ROOT/src/server/connection.rs"
    "$REPO_ROOT/src/ipc.rs"
    "$REPO_ROOT/src/ipc/auth.rs"
    "$REPO_ROOT/src/platform/windows.rs"
    "$REPO_ROOT/src/server/terminal_helper.rs"
    "$SCRIPT_DIR/smoke-server-stage.sh"
    "$SCRIPT_DIR/smoke-process-guard.py"
)
readonly RUST_AUDIT_SOURCE="$SCRIPT_DIR/audit.sh"
readonly RUST_AUDIT_POLICY_SOURCE="$SCRIPT_DIR/rust-audit-policy.py"
readonly RUST_AUDIT_CHECKER="$SCRIPT_DIR/verify-rust-audit-authority.py"
readonly RUST_AUDIT_DOCKERFILE_SOURCE="$SCRIPT_DIR/Dockerfile.audit"
readonly ANDROID_KEYSTORE_SOURCE="$SCRIPT_DIR/gen-android-keystore.sh"
readonly ANDROID_KEYSTORE_INNER="$SCRIPT_DIR/android-keystore-generate.sh"
readonly ANDROID_KEYSTORE_CHECKER="$SCRIPT_DIR/verify-android-keystore-authority.py"
readonly ANDROID_BUILDER_SOURCE="$SCRIPT_DIR/build-android.sh"
readonly ANDROID_APK_BUILD_SOURCE="$SCRIPT_DIR/android-apk-build.sh"
readonly ANDROID_BUILDER_CHECKER="$SCRIPT_DIR/verify-android-builder-authority.py"
readonly ANDROID_GRADLE_SOURCE="$SCRIPT_DIR/test-android-gradle-cache.sh"
readonly ANDROID_GRADLE_CHECKER="$SCRIPT_DIR/verify-android-gradle-authority.py"
readonly ANDROID_BUILDER_IMAGE_CHECKER="$SCRIPT_DIR/verify-android-builder-image-authority.py"
readonly DEB_BUILDER_IMAGE_CHECKER="$SCRIPT_DIR/verify-deb-builder-image-authority.py"
readonly DEBIAN_BUILDER_SOURCE="$SCRIPT_DIR/build-debian.sh"
readonly DEBIAN_BUILDER_AUTHORITY_CHECKER="$SCRIPT_DIR/verify-debian-builder-authority.py"
readonly SYSTEMD_RUNTIME_LIBS_SOURCE="$SCRIPT_DIR/stage-debian-systemd-runtime-libs.sh"
readonly SYSTEMD_LIFECYCLE_GUEST_SOURCE="$SCRIPT_DIR/smoke-debian-systemd-lifecycle-guest.sh"
readonly SYSTEMD_LOGINCTL_SOURCE="$SCRIPT_DIR/smoke-debian-systemd-loginctl.sh"
readonly DEBIAN_PACKAGE_AUTHORITY_SOURCE="$SCRIPT_DIR/verify-debian-package-authority.py"
readonly SYSTEMD_UNIT_SOURCE="$REPO_ROOT/res/rustdesk.service"
readonly DEV_CHECK_DOCKERFILE_SOURCE="$SCRIPT_DIR/Dockerfile.devcheck"
readonly WIN_HELPER_IMAGE_CHECKER="$SCRIPT_DIR/verify-win-helper-image-authority.py"
readonly WINDOWS_HELPER_AUTHORITY_CHECKER="$SCRIPT_DIR/verify-windows-helper-authority.py"
readonly WINDOWS_HELPER_RUNTIME_TEST="$SCRIPT_DIR/test-windows-helper-vm-runtime.sh"
readonly ANDROID_BUILDER_DOCKERFILE="$SCRIPT_DIR/Dockerfile.android-builder"
readonly DEB_BUILDER_DOCKERFILE="$SCRIPT_DIR/Dockerfile.deb-builder"
readonly WIN_HELPER_DOCKERFILE="$SCRIPT_DIR/Dockerfile.win-helper"
readonly BUILDER_BOOTSTRAP_SEAL_DOCKERFILE="$SCRIPT_DIR/Dockerfile.builder-bootstrap-seal"
readonly ANDROID_BUILDER_CERTIFICATION_DOCKERFILE="$SCRIPT_DIR/Dockerfile.android-builder-certify"
readonly DEB_BUILDER_CERTIFICATION_DOCKERFILE="$SCRIPT_DIR/Dockerfile.deb-builder-certify"
readonly WIN_HELPER_CERTIFICATION_DOCKERFILE="$SCRIPT_DIR/Dockerfile.win-helper-certify"
readonly WINDOWS_HELPER_RUNTIME_SOURCE="$SCRIPT_DIR/windows-helper-runtime.sh"
readonly WINDOWS_HELPER_EXTRACTOR="$SCRIPT_DIR/windows-helper-extract-kernel.py"
readonly WINDOWS_GOLDEN_INSPECTOR="$SCRIPT_DIR/windows-golden-inspect.sh"
readonly WINDOWS_BUILD_SOURCE="$SCRIPT_DIR/build-windows-vm.sh"
readonly WINDOWS_PROVISION_SOURCE="$SCRIPT_DIR/provision-windows-vm.sh"
readonly WINDOWS_GOLDEN_SOURCE="$SCRIPT_DIR/verify-windows-golden.sh"
readonly ANDROID_RUST_SOURCE="$SCRIPT_DIR/android-rust-check.sh"
readonly ANDROID_EMULATOR_BOOT_SOURCE="$SCRIPT_DIR/smoke-android-emulator-boot.sh"
readonly ANDROID_EMULATOR_APP_SOURCE="$SCRIPT_DIR/android-emulator-app-check.sh"
readonly ANDROID_EMULATOR_RUNTIME_SOURCE="$SCRIPT_DIR/android-emulator-runtime-check.sh"
readonly ANDROID_RECENTS_DRIVER_SOURCE="$SCRIPT_DIR/AndroidRecentsDismiss.java"
readonly ANDROID_EMULATOR_OBSERVER_DEPENDENCIES="$SCRIPT_DIR/android-emulator-frame-observer-dependencies.tsv"
readonly ANDROID_EMULATOR_APK_VERIFIER="$SCRIPT_DIR/verify-android-emulator-apk.py"
readonly ANDROID_APK_MANIFEST_VERIFIER="$SCRIPT_DIR/verify-android-apk-manifest.py"
readonly ARTIFACT_RESULT_PUBLISHER_SOURCE="$SCRIPT_DIR/publish-artifact-result.py"
readonly ANDROID_ARTIFACT_DESTINATION=android-x86_64-test
readonly OFFLINE_IMAGE_PROVENANCE_SOURCE="$SCRIPT_DIR/offline-image-provenance.py"
readonly ONLINE_FETCH_SOURCE="$SCRIPT_DIR/online-fetch.sh"
readonly ONLINE_FETCH_VM_SOURCE="$SCRIPT_DIR/online-fetch-vm.sh"
readonly ONLINE_FETCH_VM_GUEST_SOURCE="$SCRIPT_DIR/online-fetch-vm-guest.sh"
readonly ONLINE_FETCH_ENTRY_PREFLIGHT="$SCRIPT_DIR/verify-online-fetch-vm-entry.sh"
readonly ONLINE_FETCH_AUTHORITY_CHECKER="$SCRIPT_DIR/verify-online-fetch-container-authority.py"
readonly ONLINE_FETCH_RENAME_CHECKER="$SCRIPT_DIR/verify-online-fetch-virtiofs-rename.py"
readonly FIXED_ARCHIVE_HELPER="$SCRIPT_DIR/online-fixed-archive-output.py"
readonly PE_CANONICALIZER_SOURCE="$SCRIPT_DIR/canonicalize-pe.py"
readonly WINDOWS_SERVICE_RESULT_SOURCE="$SCRIPT_DIR/verify-windows-installed-service-result.py"
readonly WINDOWS_SERVICE_HASH_TEST="$SCRIPT_DIR/test-windows-installed-service-hash.py"
readonly FIXED_ARCHIVE_MANIFEST="$REPO_ROOT/res/vcpkg/libvpx/fixed-archive-acquisition-v1.txt"
readonly FIXED_ARCHIVE_WINDOWS_TOOLS="$REPO_ROOT/res/vcpkg/libvpx/windows-tools.sha512"
readonly FIXED_ARCHIVE_WIX_RETIRE="$SCRIPT_DIR/online-wix-nuget-retire.py"
readonly BASE_METADATA_TEST="$SCRIPT_DIR/test-verifier-vm-base-metadata.sh"
readonly BASE_METADATA_SOURCE="$SCRIPT_DIR/verifier-vm-base-metadata.sh"
readonly ONLINE_PUB_CACHE_OUTPUT_SOURCE="$SCRIPT_DIR/online-pub-cache-output.py"
readonly ONLINE_GRADLE_OUTPUT_SOURCE="$SCRIPT_DIR/online-gradle-output.py"
readonly ONLINE_GRADLE_OUTPUT_AUTHORITY_CHECKER="$SCRIPT_DIR/verify-online-fetch-gradle-output-authority.py"
readonly ANDROID_GRADLE_CACHE_PROJECTOR="$SCRIPT_DIR/android-gradle-cache.py"
readonly ANDROID_GRADLE_WRAPPER_PROPERTIES="$REPO_ROOT/flutter/android/gradle/wrapper/gradle-wrapper.properties"
readonly DART_AUDIT_SOURCE="$SCRIPT_DIR/dart-audit.sh"
readonly DART_AUDIT_RESULT_SOURCE="$SCRIPT_DIR/dart-audit-result.py"
readonly DART_AUDIT_CHECKER="$SCRIPT_DIR/verify-dart-audit-authority.py"
readonly REQUIREMENTS_SOURCE="$REPO_ROOT/requirements.html"
readonly HARDENING_SOURCE="$REPO_ROOT/HARDENING_STATUS.md"
readonly LEDGER_TOKEN_COUNT_SOURCE="$SCRIPT_DIR/count-ledger-tokens.py"
readonly MEDIA_BOOT_SOURCE="$SCRIPT_DIR/verifier-media-boot.py"
readonly MEDIA_GUEST_SOURCE="$SCRIPT_DIR/verifier-media-guest.py"
readonly MEDIA_KERNEL_PACKAGE="$PROJECT_STORAGE/online/candidates/verifier-media-kernel/linux-image-6.1.0-50-amd64_6.1.176-1_amd64.deb"
readonly VM_HOST_NETWORK_SOURCE="$SCRIPT_DIR/vm-host-network.py"
readonly VM_HOST_NETWORK_TEST="$SCRIPT_DIR/test-vm-host-network.py"
readonly VM_RUN_SOCKETS_SOURCE="$SCRIPT_DIR/vm-run-sockets.py"
readonly LEDGER_TOKENIZER_ARCHIVE="$PROJECT_STORAGE/online/candidates/ledger-tokenizer/ledger-tokenizer-inputs.tar.gz"
readonly BOOT_DERIVER="$SCRIPT_DIR/derive-verifier-vm-boot-assets.sh"
readonly CAPTURE_HELPER="$SCRIPT_DIR/bounded-unix-stream-capture.py"
readonly CLEANUP_HELPER="$SCRIPT_DIR/verify-private-tree-closure.py"
readonly LIB_SOURCE="$SCRIPT_DIR/lib.sh"
readonly PIN_SOURCE="$SCRIPT_DIR/pins.env"
readonly ENGINE_PREPARE_SOURCE="$SCRIPT_DIR/prepare-flutter-linux-engine.py"
readonly ENGINE_RETIREMENT_PATCH="$REPO_ROOT/res/flutter/linux-accessibility-retirement.patch"
readonly ENGINE_RETIREMENT_TEST="$SCRIPT_DIR/test-flutter-linux-accessible-retirement.cc"
readonly ENGINE_SETTINGS_TEST="$SCRIPT_DIR/test-flutter-linux-settings.cc"
readonly ENGINE_COMPOSITOR_TEST="$SCRIPT_DIR/test-flutter-linux-compositor.cc"
readonly ENGINE_GRAPH_ROOT="$PROJECT_STORAGE/online/candidates/flutter-linux-engine-graph"
readonly ENGINE_METADATA_ROOT="$PROJECT_STORAGE/online/candidates/flutter-linux-engine-git-metadata"
readonly ENGINE_SYSROOTS_ROOT="$PROJECT_STORAGE/online/candidates/flutter-linux-engine-sysroots"
readonly SERIAL_LIMIT=8388608
if [ "$MODE" = android-emulator-boot ] \
   || [ "$MODE" = android-emulator-app ] \
   || [ "$MODE" = android-emulator-runtime ]; then
    readonly VM_CPUS=8
else
    readonly VM_CPUS=4
fi
if [ "$MODE:$MEDIA_NOKHWA" = media-kernel-tests:1 ]; then
    readonly VM_TIMEOUT_SECONDS=360
    readonly OVERLAY_SIZE=16G
    readonly VM_MEMORY=4096
elif [ "$MODE" = media-kernel-tests ]; then
    readonly VM_TIMEOUT_SECONDS=240
    readonly OVERLAY_SIZE=6G
    readonly VM_MEMORY=2048
elif [ "$MODE" = debian-systemd-lifecycle ]; then
    readonly VM_TIMEOUT_SECONDS=480
    readonly OVERLAY_SIZE=8G
    readonly VM_MEMORY=2048
elif [ "$MODE" = android-rust-lifecycle-tests ]; then
    if [[ "$RUST_TEST_PROFILE" = named-tests || "$RUST_TEST_PROFILE" = viewer-video || "$RUST_TEST_PROFILE" = video-qos || "$RUST_TEST_PROFILE" = option-ack || "$RUST_TEST_PROFILE" = android-client-drain || "$RUST_TEST_PROFILE" = resolution-parent || "$RUST_TEST_PROFILE" = file-receive-caller || "$RUST_TEST_PROFILE" = viewer-resume ]]; then
        readonly VM_TIMEOUT_SECONDS=900
    elif [[ "$RUST_TEST_PROFILE" = recording-output || "$RUST_TEST_PROFILE" = video-vpx || "$RUST_TEST_PROFILE" = remote-restart || "$RUST_TEST_PROFILE" = viewer-credentials || "$RUST_TEST_PROFILE" = local-file-listing || "$RUST_TEST_PROFILE" = cm-read-tick || "$RUST_TEST_PROFILE" = cm-file-log || "$RUST_TEST_PROFILE" = cm-duration || "$RUST_TEST_PROFILE" = idle-timeout ]]; then
        readonly VM_TIMEOUT_SECONDS=600
    elif [[ "$RUST_TEST_PROFILE" = pake-backend-default || "$RUST_TEST_PROFILE" = pake-backend-serial ]]; then
        readonly VM_TIMEOUT_SECONDS=660
    elif [[ "$RUST_TEST_PROFILE" != integration && "$RUST_TEST_PROFILE" != windows-rust-check ]]; then
        readonly VM_TIMEOUT_SECONDS=300
    else
        readonly VM_TIMEOUT_SECONDS=2400
    fi
    readonly OVERLAY_SIZE=40G
    if [[ "$RUST_TEST_PROFILE" = named-tests || "$RUST_TEST_PROFILE" = clipboard-filetime || "$RUST_TEST_PROFILE" = recording-output || "$RUST_TEST_PROFILE" = viewer-video || "$RUST_TEST_PROFILE" = video-qos || "$RUST_TEST_PROFILE" = video-qos-controller || "$RUST_TEST_PROFILE" = video-vpx || "$RUST_TEST_PROFILE" = option-ack || "$RUST_TEST_PROFILE" = resolution-parent || "$RUST_TEST_PROFILE" = file-receive-caller \
        || "$RUST_TEST_PROFILE" = remote-restart || "$RUST_TEST_PROFILE" = viewer-credentials || "$RUST_TEST_PROFILE" = viewer-resume || "$RUST_TEST_PROFILE" = local-file-listing || "$RUST_TEST_PROFILE" = android-client-drain || "$RUST_TEST_PROFILE" = cm-read-tick || "$RUST_TEST_PROFILE" = cm-file-log || "$RUST_TEST_PROFILE" = cm-duration \
        || "$RUST_TEST_PROFILE" = idle-timeout || "$RUST_TEST_PROFILE" = input-revocation \
        || "$RUST_TEST_PROFILE" = clipboard || "$RUST_TEST_PROFILE" = windows-rust-check ]]; then
        readonly VM_MEMORY=6144
    elif [[ "$RUST_TEST_PROFILE" = installer-package || "$RUST_TEST_PROFILE" = pake-timing || "$RUST_TEST_PROFILE" = pake-allocation \
        || "$RUST_TEST_PROFILE" = pake-backend-default || "$RUST_TEST_PROFILE" = pake-backend-serial ]]; then
        readonly VM_MEMORY=4096
    elif [[ "$RUST_TEST_PROFILE" = windows-service-protocol || "$RUST_TEST_PROFILE" = main-config-key || "$RUST_TEST_PROFILE" = language-selection || "$RUST_TEST_PROFILE" = windows-pointer || "$RUST_TEST_PROFILE" = linux-resource-limits || "$RUST_TEST_PROFILE" = linux-xrandr-query || "$RUST_TEST_PROFILE" = resolution-restoration \
        || "$RUST_TEST_PROFILE" = linux-resolution-lifetime || "$RUST_TEST_PROFILE" = audio-mailbox \
        || "$RUST_TEST_PROFILE" = audio-buffer || "$RUST_TEST_PROFILE" = fusermount-fd \
        || "$RUST_TEST_PROFILE" = fusermount-process || "$RUST_TEST_PROFILE" = file-block \
        || "$RUST_TEST_PROFILE" = control-egress || "$RUST_TEST_PROFILE" = android-key-modifiers \
        || "$RUST_TEST_PROFILE" = cliprdr-read ]]; then
        readonly VM_MEMORY=2048
    else
        readonly VM_MEMORY=16384
    fi
elif [[ "$MODE" = linux-service-uid-tests || "$MODE" = linux-systemd-notification-tests || "$MODE" = linux-ipc-parent-tests ]]; then
    readonly VM_TIMEOUT_SECONDS=300
    readonly OVERLAY_SIZE=8G
    readonly VM_MEMORY=2048
elif [ "$MODE" = android-rust-target-check ]; then
    readonly VM_TIMEOUT_SECONDS=3600
    readonly OVERLAY_SIZE=40G
    readonly VM_MEMORY=16384
elif [ "$MODE" = hbb-common-fs ]; then
    if [ "$RUST_TEST_PROFILE" = protobuf-parser ]; then
        readonly VM_TIMEOUT_SECONDS=300
        readonly VM_MEMORY=2048
    elif [ "$RUST_TEST_PROFILE" = tcp-key-transition ]; then
        readonly VM_TIMEOUT_SECONDS=300
        readonly VM_MEMORY=4096
    elif [ "$HBB_LOGIND_NATIVE" -eq 1 ]; then
        readonly VM_TIMEOUT_SECONDS=300
        readonly VM_MEMORY=8192
    elif [ "$HBB_FUSE_READ_TESTS" -eq 1 ]; then
        readonly VM_TIMEOUT_SECONDS=300
        readonly VM_MEMORY=6144
    else
        # Accepted runs took up to 299 seconds.
        readonly VM_TIMEOUT_SECONDS=450
        readonly VM_MEMORY=6144
    fi
    readonly OVERLAY_SIZE=16G
elif [ "$MODE" = cpace-recovery-tests ]; then
    readonly VM_TIMEOUT_SECONDS=900
    readonly OVERLAY_SIZE=16G
    readonly VM_MEMORY=8192
elif [ "$MODE" = linux-pa-authority-tests ]; then
    readonly VM_TIMEOUT_SECONDS=900
    readonly OVERLAY_SIZE=16G
    readonly VM_MEMORY=6144
elif [ "$MODE" = flutter-model-tests ]; then
    # Accepted runs that generate the bridge first took up to 303 seconds.
    if [[ "$FLUTTER_TEST_PROFILE" = file-columns || "$FLUTTER_TEST_PROFILE" = trackpad-speed || "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = audio-input ]]; then
        readonly VM_TIMEOUT_SECONDS=600
        readonly OVERLAY_SIZE=12G
        readonly VM_MEMORY=2560
    elif [[ "$FLUTTER_TEST_PROFILE" = locales || "$FLUTTER_TEST_PROFILE" = draggable-divider || "$FLUTTER_TEST_PROFILE" = menu-button || "$FLUTTER_TEST_PROFILE" = help-button || "$FLUTTER_TEST_PROFILE" = password-fields ]]; then
        readonly VM_TIMEOUT_SECONDS=300
        readonly OVERLAY_SIZE=12G
        readonly VM_MEMORY=2048
    elif [[ "$FLUTTER_TEST_PROFILE" = keyboard-layout || "$FLUTTER_TEST_PROFILE" = credential-dialog || "$FLUTTER_TEST_PROFILE" = screenshot-save ]]; then
        readonly VM_TIMEOUT_SECONDS=600
        readonly OVERLAY_SIZE=12G
        readonly VM_MEMORY=3072
    elif [[ "$FLUTTER_TEST_PROFILE" = auto-disconnect || "$FLUTTER_TEST_PROFILE" = combo-box || "$FLUTTER_TEST_PROFILE" = image-quality || "$FLUTTER_TEST_PROFILE" = modifier-release ]]; then
        readonly VM_TIMEOUT_SECONDS=600
        readonly OVERLAY_SIZE=12G
        readonly VM_MEMORY=4096
    elif [ "$FLUTTER_TEST_PROFILE" != models ]; then
        readonly VM_TIMEOUT_SECONDS=600
        readonly OVERLAY_SIZE=12G
        readonly VM_MEMORY=4096
    else
        readonly VM_TIMEOUT_SECONDS=1800
        readonly OVERLAY_SIZE=24G
        readonly VM_MEMORY=8192
    fi
elif [ "$MODE" = network-impairment-probe ]; then
    readonly VM_TIMEOUT_SECONDS=150
    readonly OVERLAY_SIZE=6G
    readonly VM_MEMORY=2048
elif [ "$MODE" = android-owner-tests ]; then
    readonly VM_TIMEOUT_SECONDS=300
    readonly OVERLAY_SIZE=8G
    readonly VM_MEMORY=2048
elif [ "$MODE" = debian-maintainer-tests ]; then
    readonly VM_TIMEOUT_SECONDS=420
    readonly OVERLAY_SIZE=6G
    readonly VM_MEMORY=2048
elif [ "$MODE" = libyuv-port-tests ]; then
    readonly VM_TIMEOUT_SECONDS=900
    readonly OVERLAY_SIZE=12G
    readonly VM_MEMORY=8192
elif [ "$MODE" = debian-package-tests ] || [ "$MODE" = linux-launcher-tests ]; then
    readonly VM_TIMEOUT_SECONDS=300
    readonly OVERLAY_SIZE=8G
    readonly VM_MEMORY=2048
elif [ "$MODE" = pe-canonicalizer-tests ] || [ "$MODE" = windows-service-result-tests ] || [ "$MODE" = fixed-archive-tests ] || { [ "$MODE" = debian-polkit-tests ] || [ "$MODE" = debian-elf-role-tests ]; } || [ "$MODE" = ledger-token-count ] || [ "$MODE" = host-network-tests ] || [ "$MODE" = dependency-inventory ]; then
    readonly VM_TIMEOUT_SECONDS=150
    readonly OVERLAY_SIZE=6G
    readonly VM_MEMORY=2048
elif [ "$MODE" = linux-service-receiver-tests ]; then
    if [ "$LINUX_RECEIVER_PROFILE" = convergence-failure ] || [ "$LINUX_RECEIVER_PROFILE" = notification-failure ]; then
        readonly VM_TIMEOUT_SECONDS=780
    else
        readonly VM_TIMEOUT_SECONDS=300
    fi
    readonly OVERLAY_SIZE=12G
    readonly VM_MEMORY=4096
elif [ "$MODE" = android-frame-tests ] || [ "$MODE" = x11-display-tests ]; then
    if [ "$X11_CLIPBOARD_ONLY" -eq 1 ]; then
        readonly VM_TIMEOUT_SECONDS=300
    else
        readonly VM_TIMEOUT_SECONDS=240
    fi
    readonly OVERLAY_SIZE=12G
    readonly VM_MEMORY=4096
elif [ "$MODE" = linux-flutter-engine-prepare ]; then
    readonly VM_TIMEOUT_SECONDS=300
    readonly OVERLAY_SIZE=16G
    readonly VM_MEMORY=4096
elif [ "$MODE" = linux-flutter-engine-build ]; then
    readonly VM_TIMEOUT_SECONDS=7800
    readonly OVERLAY_SIZE=32G
    readonly VM_MEMORY=16384
elif [ "$MODE" = android-peer-build ]; then
    readonly OVERLAY_SIZE=40G
    if [ "$PEER_BUILD_PROFILE" = bounded ]; then
        readonly VM_TIMEOUT_SECONDS=600
        readonly VM_MEMORY=8192
    else
        readonly VM_TIMEOUT_SECONDS=2400
        readonly VM_MEMORY=16384
    fi
elif [ "$MODE" = cm-file-replay ]; then
    readonly VM_TIMEOUT_SECONDS=2400
    readonly OVERLAY_SIZE=40G
    readonly VM_MEMORY=16384
elif [ "$MODE" = android-emulator-boot ]; then
    if [ "$ANDROID_STORAGE_TESTS" -eq 1 ]; then
        readonly VM_TIMEOUT_SECONDS=600
        readonly VM_MEMORY=10240
    else
        readonly VM_TIMEOUT_SECONDS=7200
        readonly VM_MEMORY=16384
    fi
    readonly OVERLAY_SIZE=32G
elif [ "$MODE" = android-emulator-app ]; then
    readonly VM_TIMEOUT_SECONDS=21600
    readonly OVERLAY_SIZE=64G
    readonly VM_MEMORY=20480
elif [ "$MODE" = android-emulator-runtime ]; then
    if [ "$ANDROID_RUNTIME_EXTENSION" = --soak ]; then
        readonly VM_TIMEOUT_SECONDS=10800
    else
        readonly VM_TIMEOUT_SECONDS=7200
    fi
    readonly OVERLAY_SIZE=48G
    readonly VM_MEMORY=18432
elif [ "$MODE" = apple-conform ]; then
    if [ "$APPLE_CURSOR_ONLY" -eq 1 ] || [ "$APPLE_FILE_MODE_ONLY" -eq 1 ]; then
        readonly VM_TIMEOUT_SECONDS=300
        readonly OVERLAY_SIZE=12G
        readonly VM_MEMORY=4096
    else
        readonly VM_TIMEOUT_SECONDS=3600
        readonly OVERLAY_SIZE=40G
        readonly VM_MEMORY=16384
    fi
elif [ "$MODE" = flutter-peer-presentation ]; then
    if [ "$FLUTTER_APP_REPLAY" -eq 1 ]; then
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 21 ]; then
            # The healthy cadence plus twelve impairment cycles, setup and joined cleanup.
            readonly VM_TIMEOUT_SECONDS=15480
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 20 ]; then
            # Four-minute baseline plus four-hour measurement, setup and joined cleanup.
            readonly VM_TIMEOUT_SECONDS=15120
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 2 ]; then
            # Integration: the unchanged 600-second recovery deadline plus setup and joined cleanup.
            readonly VM_TIMEOUT_SECONDS=900
        elif [ "$FLUTTER_NETWORK_IMPAIRMENT" -eq 8 ]; then
            readonly VM_TIMEOUT_SECONDS=15540
        elif [ "$FLUTTER_NETWORK_IMPAIRMENT" -eq 7 ]; then
            readonly VM_TIMEOUT_SECONDS=15360
        elif [ "$FLUTTER_VIEWER_SOAK" -eq 1 ] || [ "$FLUTTER_INPUT_SOAK" -eq 1 ]; then
            readonly VM_TIMEOUT_SECONDS=15120
        else
            readonly VM_TIMEOUT_SECONDS=1200
        fi
        readonly OVERLAY_SIZE=12G
        readonly VM_MEMORY=10240
    elif [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        readonly VM_TIMEOUT_SECONDS=7200
        readonly OVERLAY_SIZE=48G
        readonly VM_MEMORY=14336
    else
        readonly VM_TIMEOUT_SECONDS=7200
        readonly OVERLAY_SIZE=48G
        readonly VM_MEMORY=24576
    fi
elif [ "$MODE" = dart-audit ]; then
    readonly VM_TIMEOUT_SECONDS=300
    readonly OVERLAY_SIZE=8G
    readonly VM_MEMORY=2048
elif [ "$MODE" = rust-audit ]; then
    readonly VM_TIMEOUT_SECONDS=600
    readonly OVERLAY_SIZE=8G
    readonly VM_MEMORY=4096
else
    readonly VM_TIMEOUT_SECONDS=150
    readonly OVERLAY_SIZE=6G
    readonly VM_MEMORY=2048
fi

RUN=
RUN_ID=
RUN_MARKER=
RUN_MARKER_ID=
RUN_ADMISSION_FD=
VM_OWNER_PID=
VM_OWNER_START=
VM_PID=
VM_START=
CAPTURE_PID=
CAPTURE_START=
OUTPUT_CAPTURE_PID=
OUTPUT_CAPTURE_START=
LISTENER_BASELINE_RECORDED=0
LISTENER_AFTER_RECORDED=0
KERNEL_FD=
INITRD_FD=
ANDROID_ARTIFACT_INPUT_FD=
VIRTIOFSD_PIDS=()
VIRTIOFSD_STARTS=()
VIRTIOFSD_LOGS=()
VIRTIOFS_SOCKETS=()
VIRTIOFSD_BINARY=
ARTIFACT_OUTPUT_FD=
ARTIFACT_OUTPUT_PARENT=
ARTIFACT_OUTPUT_PARENT_ID=
ARTIFACT_PUBLISHED=0
ARTIFACT_STATE_ROOT_ID=
FLUTTER_APP_BUILD_CONTEXT=
FLUTTER_APP_RECIPE_SHA256=
FLUTTER_APP_PENDING=
FLUTTER_APP_MANIFEST_SHA256=
FLUTTER_APP_INPUT_FD=
FLUTTER_APP_INPUT_PARENT=
FLUTTER_APP_INPUT_ROOT=
FLUTTER_APP_INPUT_ID=
FLUTTER_APP_INPUT_INVENTORY=
FLUTTER_APP_TREE=
FLUTTER_APP_ENGINE_ROOT=
FLUTTER_APP_ENGINE_ID=
FLUTTER_APP_ENGINE_FD=
FLUTTER_APP_ENGINE_INVENTORY=
FLUTTER_APP_ENGINE_CONTEXT=
ANDROID_ARTIFACT_PENDING=
ANDROID_ARTIFACT_SHA256=
ANDROID_ARTIFACT_INPUT_ROOT=
ANDROID_ARTIFACT_INPUT_ID=
ANDROID_ARTIFACT_INPUT_INVENTORY=
ANDROID_RUNTIME_ARTIFACT_TREE=
ANDROID_PEER_INPUT_FD=
ANDROID_PEER_INPUT_ROOT=
ANDROID_PEER_SHARE_ROOT=
ANDROID_PEER_SHARE_ID=
ANDROID_PEER_INPUT_ID=
ANDROID_PEER_INPUT_INVENTORY=
ANDROID_RUNTIME_PEER_TREE=
RUN_COMPLETE=0

fail() {
    printf 'verifier-VM authority smoke: %s\n' "$*" >&2
    exit 1
}

source "$SCRIPT_DIR/vm-transient-storage.sh"
vm_storage_locate
# Builds publish here, and replays read the artifacts of landed commits from here.
readonly FLUTTER_ENGINE_STATE_ROOT="$VM_ARTIFACT_ROOT/flutter-linux-engine-artifacts"
readonly FLUTTER_APP_STATE_ROOT="$VM_ARTIFACT_ROOT/linux-flutter-app-artifacts"
readonly ANDROID_PEER_STATE_ROOT="$VM_ARTIFACT_ROOT/android-peer-artifacts"
if [ "$MODE" = android-peer-build ]; then
    readonly ANDROID_ARTIFACT_STATE_ROOT="$ANDROID_PEER_STATE_ROOT"
else
    readonly ANDROID_ARTIFACT_STATE_ROOT="$VM_ARTIFACT_ROOT/android-emulator-artifacts"
fi
if [ "$MODE" = linux-flutter-engine-build ]; then
    readonly ARTIFACT_PUBLICATION_STATE_ROOT="$FLUTTER_ENGINE_STATE_ROOT"
elif [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
    readonly ARTIFACT_PUBLICATION_STATE_ROOT="$FLUTTER_APP_STATE_ROOT"
else
    readonly ARTIFACT_PUBLICATION_STATE_ROOT="$ANDROID_ARTIFACT_STATE_ROOT"
fi
readonly RUN_ROOT="${VERIFIER_VM_RUN_ROOT:-$VM_RUN_ROOT}"

# Diagnostics live under the run root. The shared input root holds an empty marker of the same
# name, which the acquisition launcher refuses, and the lock that keeps its writers alone.
reserve_verifier_run() {
    local descriptor root_id entry allocated acquisition_root shared_descriptor shared_id
    local lock_mode=--shared
    [ "$RUN_ROOT" != "$INPUT_ROOT" ] \
        || fail 'the run root must differ from the shared verifier inputs'
    [ -d "$RUN_ROOT" ] && [ ! -L "$RUN_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$RUN_ROOT")" = "$RUN_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$RUN_ROOT")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail "run-root authority differs: $RUN_ROOT"
    [ -d "$INPUT_ROOT" ] && [ ! -L "$INPUT_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$INPUT_ROOT")" = "$INPUT_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$INPUT_ROOT")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail "shared verifier-VM run-root authority differs: $INPUT_ROOT"
    shared_id=$(/usr/bin/stat -c '%d:%i' -- "$INPUT_ROOT") \
        || fail 'cannot identify the shared verifier-VM run root'
    exec {shared_descriptor}<"$INPUT_ROOT" \
        || fail 'cannot retain the shared verifier-VM run root'
    [ -d "/proc/$$/fd/$shared_descriptor" ] \
        && [ "$(/usr/bin/stat -Lc '%d:%i:%u:%g:%a' -- \
             "/proc/$$/fd/$shared_descriptor")" = "$shared_id:$HOST_UID:$HOST_GID:700" ] \
        || fail 'retained shared verifier-VM run-root authority differs'
    # Runs that only read the shared inputs may overlap. The queue keeps a writer alone; this
    # lock makes the kernel enforce it, also against the acquisition launcher.
    if [ "$VM_WRITES_INPUTS" -eq 1 ]; then lock_mode=--exclusive; fi
    /usr/bin/flock "$lock_mode" --nonblock "$shared_descriptor" \
        || fail 'another run is changing or using the shared verifier inputs'
    root_id=$(/usr/bin/stat -c '%d:%i' -- "$RUN_ROOT") \
        || fail 'cannot identify the verifier-VM run root'
    exec {descriptor}<"$RUN_ROOT" \
        || fail 'cannot retain the verifier-VM run root'
    [ -d "/proc/$$/fd/$descriptor" ] \
        && [ "$(/usr/bin/stat -Lc '%d:%i:%u:%g:%a' -- \
             "/proc/$$/fd/$descriptor")" = "$root_id:$HOST_UID:$HOST_GID:700" ] \
        || fail 'retained verifier-VM run-root authority differs'
    if [ "${MODE:-}" = linux-flutter-engine-build ] && { [ -e "$FLUTTER_ENGINE_STATE_ROOT" ] || [ -L "$FLUTTER_ENGINE_STATE_ROOT" ]; }; then
        [ -d "$FLUTTER_ENGINE_STATE_ROOT" ] && [ ! -L "$FLUTTER_ENGINE_STATE_ROOT" ] \
            && [ "$(/usr/bin/readlink -f -- "$FLUTTER_ENGINE_STATE_ROOT")" = "$FLUTTER_ENGINE_STATE_ROOT" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$FLUTTER_ENGINE_STATE_ROOT")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'Flutter engine artifact state authority differs'
        [ -z "$(/usr/bin/find "$FLUTTER_ENGINE_STATE_ROOT" -mindepth 1 -maxdepth 1 -print -quit)" ] \
            || fail 'an earlier Flutter engine artifact remains; reuse it or explicitly reconcile it before building another'
    fi
    if [ "${FLUTTER_APP_BUILD_ONLY:-0}" -eq 1 ] && { [ -e "$FLUTTER_APP_STATE_ROOT" ] || [ -L "$FLUTTER_APP_STATE_ROOT" ]; }; then
        [ -d "$FLUTTER_APP_STATE_ROOT" ] && [ ! -L "$FLUTTER_APP_STATE_ROOT" ] \
            && [ "$(/usr/bin/readlink -f -- "$FLUTTER_APP_STATE_ROOT")" = "$FLUTTER_APP_STATE_ROOT" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$FLUTTER_APP_STATE_ROOT")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'Linux Flutter app artifact state authority differs'
    fi
    if [ "${MODE:-}" = android-peer-build ] && { [ -e "$ANDROID_ARTIFACT_STATE_ROOT" ] || [ -L "$ANDROID_ARTIFACT_STATE_ROOT" ]; }; then
        [ -d "$ANDROID_ARTIFACT_STATE_ROOT" ] && [ ! -L "$ANDROID_ARTIFACT_STATE_ROOT" ] \
            && [ "$(/usr/bin/readlink -f -- "$ANDROID_ARTIFACT_STATE_ROOT")" = "$ANDROID_ARTIFACT_STATE_ROOT" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ANDROID_ARTIFACT_STATE_ROOT")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'Android peer artifact state authority differs'
    fi
    for entry in "/proc/$$/fd/$shared_descriptor"/run.*; do
        # A run removes its entries before it gives up its ticket, so look again after that.
        if vm_run_is_live "${entry##*/}"; then continue; fi
        [ -e "$entry" ] || [ -L "$entry" ] || continue
        fail "earlier verifier run remains: $INPUT_ROOT/${entry##*/}; recover it as \"Interrupted runs\" in scripts/README.md describes"
    done
    acquisition_root="/proc/$$/fd/$shared_descriptor/online-fetch-runs"
    if [ -e "$acquisition_root" ] || [ -L "$acquisition_root" ]; then
        [ -d "$acquisition_root" ] && [ ! -L "$acquisition_root" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$acquisition_root")" = \
                 "$HOST_UID:$HOST_GID:700" ] \
            || fail 'acquisition-VM run-root authority differs'
        for entry in "$acquisition_root"/run.*; do
            [ -e "$entry" ] || [ -L "$entry" ] || continue
            fail "earlier verifier run remains: $INPUT_ROOT/online-fetch-runs/${entry##*/}; recover it as \"Interrupted runs\" in scripts/README.md describes"
        done
    fi
    for entry in "/proc/$$/fd/$descriptor"/run.*; do
        # A run removes its entries before it gives up its ticket, so look again after that.
        if vm_run_is_live "${entry##*/}"; then continue; fi
        [ -e "$entry" ] || [ -L "$entry" ] || continue
        fail "earlier verifier run remains: $RUN_ROOT/${entry##*/}; recover it as \"Interrupted runs\" in scripts/README.md describes"
    done
    allocated="/proc/$$/fd/$shared_descriptor/$VM_RUN_NAME"
    /usr/bin/mkdir -m 0700 -- "$allocated" \
        || fail 'cannot reserve the shared verifier-VM run marker'
    RUN_MARKER="$INPUT_ROOT/${allocated##*/}"
    RUN_MARKER_ID=$(/usr/bin/stat -c '%d:%i' -- "$allocated") \
        || fail 'cannot identify the shared verifier-VM run marker'
    allocated="/proc/$$/fd/$descriptor/${RUN_MARKER##*/}"
    /usr/bin/mkdir -m 0700 -- "$allocated" \
        || fail 'cannot create the private verifier-VM run paired with its shared marker'
    RUN="$RUN_ROOT/${allocated##*/}"
    RUN_ID=$(/usr/bin/stat -c '%d:%i' -- "$allocated") \
        || fail 'cannot identify the private verifier-VM run'
    [ -d "$RUN_ROOT" ] && [ ! -L "$RUN_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$RUN_ROOT")" = "$RUN_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$RUN_ROOT")" = \
             "$root_id:$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/stat -Lc '%d:%i:%u:%g:%a' -- \
             "/proc/$$/fd/$shared_descriptor")" = \
             "$shared_id:$HOST_UID:$HOST_GID:700" ] \
        && [ -d "$RUN" ] && [ ! -L "$RUN" ] \
        && [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$RUN")" = \
             "$RUN_ID:$HOST_UID:$HOST_GID:700" ] \
        && [ -d "$RUN_MARKER" ] && [ ! -L "$RUN_MARKER" ] \
        && [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$RUN_MARKER")" = \
             "$RUN_MARKER_ID:$HOST_UID:$HOST_GID:700" ] \
        || fail 'reserved verifier-VM run authority differs'
    exec {descriptor}<&- || fail 'cannot close the verifier-VM run-root admission descriptor'
    RUN_ADMISSION_FD=$shared_descriptor
}

engine_prepare_input_inventory() {
    local root path
    for root in "$ENGINE_GRAPH_ROOT" "$ENGINE_METADATA_ROOT" "$ENGINE_SYSROOTS_ROOT"; do
        [ -d "$root" ] && [ ! -L "$root" ] \
            && [ "$(/usr/bin/readlink -f -- "$root")" = "$root" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$root")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail "engine candidate root authority differs: $root"
        /usr/bin/stat -c '%n:%d:%i:%u:%g:%a' -- "$root"
        for path in "$root"/*; do
            [ -f "$path" ] && [ ! -L "$path" ] \
                && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$path")" = "$HOST_UID:$HOST_GID:400:1" ] \
                || fail "engine candidate file authority differs: $path"
            /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$path"
            /usr/bin/sha256sum -- "$path"
        done
        [ -z "$(/usr/bin/find "$root" -mindepth 1 -maxdepth 1 -name '.*' -print -quit)" ] \
            || fail "hidden engine candidate entry: $root"
    done
    /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$DEV_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
    /usr/bin/sha256sum -- "$DEV_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
    engine_xvfb_input_inventory
}

engine_xvfb_input_inventory() {
    local root=$ONLINE_INPUTS/xvfb-debs file name size digest url extra count=0
    local -a files=("$SCRIPT_DIR/smoke-xvfb-prepare.sh"
        "$SCRIPT_DIR/smoke-xvfb-packages.tsv" "$SCRIPT_DIR/smoke-xvfb-files.tsv")
    [ -d "$root" ] && [ ! -L "$root" ] \
        && [ "$(/usr/bin/readlink -f -- "$root")" = "$root" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$root")" = "$HOST_UID:$HOST_GID:700" ] \
        || fail 'engine Xvfb input-root authority differs'
    for file in "${files[@]}"; do
        [ -f "$file" ] && [ ! -L "$file" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%h' -- "$file")" = "$HOST_UID:$HOST_GID:1" ] \
            || fail 'engine Xvfb source authority differs'
        verify_committed_test_source "$file"
    done
    while IFS=$'\t' read -r name size digest url extra; do
        [ -n "$name" ] || continue
        [[ "$name" == \#* ]] && continue
        [[ "$name" =~ ^[a-z0-9][a-z0-9-]*$ ]] && [ -z "$extra" ] \
            || fail 'engine Xvfb package record differs'
        file="$root/$name.deb"
        [ -f "$file" ] && [ ! -L "$file" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$file")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail 'engine Xvfb package authority differs'
        verify_sha256 "$file" "$digest"
        files+=("$file")
        count=$((count + 1))
    done <"$SCRIPT_DIR/smoke-xvfb-packages.tsv"
    [ "$count" -eq 7 ] \
        && [ "$(/usr/bin/find "$root" -mindepth 1 -maxdepth 1 -printf x)" = xxxxxxx ] \
        || fail 'engine Xvfb package closure differs'
    /usr/bin/stat -c '%n:%d:%i:%u:%g:%a' -- "$root"
    /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "${files[@]}"
    /usr/bin/sha256sum -- "${files[@]}"
}

linux_receiver_input_inventory() {
    local file root
    local -a files=("$DEV_CHECK_IMAGE_ARCHIVE" "$PROJECT_STORAGE/online/candidates/polkit-runtime/polkit-runtime-candidate.tar.gz")
    for root in "$PROJECT_STORAGE/online/candidates" "$PROJECT_STORAGE/online/candidates/polkit-runtime"; do
        [ -d "$root" ] && [ ! -L "$root" ] \
            && [ "$(/usr/bin/readlink -f -- "$root")" = "$root" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$root")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'Linux receiver candidate parent authority differs'
    done
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "${files[0]}")" = "$HOST_UID:$HOST_GID:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "${files[1]}")" = "$HOST_UID:$HOST_GID:400:1:$POLKIT_RUNTIME_CANDIDATE_ARCHIVE_SIZE" ] \
        || fail 'Linux receiver immutable runtime input authority differs'
    verify_sha256 "${files[0]}" "$SHA256_DEV_CHECK_IMAGE_ARCHIVE"
    verify_sha256 "${files[1]}" "$POLKIT_RUNTIME_CANDIDATE_ARCHIVE_SHA256"
    for file in "$SCRIPT_DIR/test-linux-service-receiver-native.py" \
        "$SCRIPT_DIR/test-linux-logind-session-selection.py" \
        "$SCRIPT_DIR/verify-linux-service-password-ipc.py" \
        "$REPO_ROOT/src/"{ipc.rs,ipc/password.rs,ipc/auth.rs,ipc/uid_policy.rs,ipc/fs.rs,core_main.rs,ui_interface.rs,flutter_ffi.rs,common.rs,platform/linux.rs,platform/windows.rs,server.rs} \
        "$REPO_ROOT/libs/hbb_common/src/config.rs" \
        "$REPO_ROOT/examples/probe_client.rs" "$REPO_ROOT/examples/smoke_readiness.rs" \
        "$REPO_ROOT/res/com.carriez.RustDesk.policy" "$REPO_ROOT/res/rustdesk.service" \
        "$REPO_ROOT/res/service-managers/openrc/rustdesk" \
        "$REPO_ROOT/libs/libxdo-sys-stub/native/"{build.py,xdo.c,xdo.h,xdo_version.h,COPYRIGHT,SOURCE.txt}; do
        [ -f "$file" ] && [ ! -L "$file" ] || fail 'Linux receiver source is absent or ambiguous'
        verify_committed_test_source "$file"
        files+=("$file")
    done
    git_closed -C "$REPO_ROOT" diff --quiet "$ANDROID_RUNTIME_PEER_COMMIT" HEAD -- \
        src libs Cargo.toml Cargo.lock build.rs .cargo examples/probe_client.rs examples/smoke_readiness.rs \
        res/rustdesk.service res/com.carriez.RustDesk.policy \
        || fail 'Linux receiver production sources differ from the retained binary source'
    /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "${files[@]}"
    /usr/bin/sha256sum -- "${files[@]}"
    engine_xvfb_input_inventory
}

installed_settings_input_inventory() {
    local archive=$PROJECT_STORAGE/online/candidates/polkit-runtime/polkit-runtime-candidate.tar.gz
    local probe_root=$ANDROID_PEER_STATE_ROOT/$INSTALLED_SETTINGS_PROBE_COMMIT/linux-x86_64-peer
    local file
    local -a app_sources=(src libs flutter Cargo.toml Cargo.lock build.rs .cargo res)
    for file in "$PROJECT_STORAGE/online/candidates" "${archive%/*}"; do
        [ -d "$file" ] && [ ! -L "$file" ] \
            && [ "$(/usr/bin/readlink -f -- "$file")" = "$file" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$file")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'installed settings runtime parent authority differs'
    done
    [ -f "$archive" ] && [ ! -L "$archive" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$archive")" = \
             "$HOST_UID:$HOST_GID:400:1:$POLKIT_RUNTIME_CANDIDATE_ARCHIVE_SIZE" ] \
        || fail 'installed settings runtime archive authority differs'
    verify_sha256 "$archive" "$POLKIT_RUNTIME_CANDIDATE_ARCHIVE_SHA256"
    if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 12 ]; then
        local audio_parent=${PA_RUNTIME_CANDIDATE%/*}
        [ -d "$audio_parent" ] && [ ! -L "$audio_parent" ] \
            && [ "$(/usr/bin/readlink -f -- "$audio_parent")" = "$audio_parent" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$audio_parent")" = "$HOST_UID:$HOST_GID:700" ] \
            && [ -f "$PA_RUNTIME_CANDIDATE" ] && [ ! -L "$PA_RUNTIME_CANDIDATE" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$PA_RUNTIME_CANDIDATE")" = \
                 "$HOST_UID:$HOST_GID:400:1:$PA_RUNTIME_CANDIDATE_ARCHIVE_SIZE" ] \
            || fail 'installed audio candidate authority differs'
        verify_sha256 "$PA_RUNTIME_CANDIDATE" "$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256"
        /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$PA_RUNTIME_CANDIDATE"
        /usr/bin/sha256sum -- "$PA_RUNTIME_CANDIDATE"
        for file in test-linux-installed-audio.py verify-pa-runtime-candidate.py; do
            verify_committed_test_source "$SCRIPT_DIR/$file"
            /usr/bin/sha256sum -- "$SCRIPT_DIR/$file"
        done
    fi
    if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 8 ]; then
        local previous=$FLUTTER_APP_STATE_ROOT/$DEBIAN_UPGRADE_APP_COMMIT
        git_closed -C "$REPO_ROOT" merge-base --is-ancestor "$DEBIAN_UPGRADE_APP_COMMIT" "$FLUTTER_APP_COMMIT" \
            || fail 'Debian upgrade baseline is not an ancestor of the selected app'
        for file in "${previous%/*}" "$previous" "$previous/linux-x86_64-flutter-app" \
            "$previous/linux-x86_64-flutter-app/bundle" "$previous/linux-x86_64-flutter-app/bundle/lib"; do
            local mode=500
            if [ "$file" = "${previous%/*}" ] || [ "$file" = "$previous" ]; then mode=700; fi
            [ -d "$file" ] && [ ! -L "$file" ] && [ "$(/usr/bin/readlink -f -- "$file")" = "$file" ] \
                && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$file")" = "$HOST_UID:$HOST_GID:$mode" ] \
                || fail 'Debian upgrade baseline parent authority differs'
            /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%y:%z' -- "$file"
        done
        [ -z "$(/usr/bin/findmnt -rn -o TARGET --submounts "$previous")" ] \
            || fail 'Debian upgrade baseline contains a descendant mount'
        for file in "$previous/linux-x86_64-flutter-app/app-manifest.json" \
            "$previous/linux-x86_64-flutter-app/bundle/lib/librustdesk.so"; do
            [ -f "$file" ] && [ ! -L "$file" ] \
                && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$file")" = "$HOST_UID:$HOST_GID:400:1" ] \
                || fail 'Debian upgrade baseline file authority differs'
            /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$file"
            /usr/bin/sha256sum -- "$file"
        done
        [ "$(/usr/bin/stat -c '%s' -- "$previous/linux-x86_64-flutter-app/app-manifest.json")" -le 524288 ] \
            && [ "$(/usr/bin/stat -c '%s' -- "$previous/linux-x86_64-flutter-app/bundle/lib/librustdesk.so")" = "$DEBIAN_UPGRADE_CORE_SIZE" ] \
            || fail 'Debian upgrade baseline size differs'
        verify_sha256 "$previous/linux-x86_64-flutter-app/app-manifest.json" "$DEBIAN_UPGRADE_APP_MANIFEST_SHA256"
        verify_sha256 "$previous/linux-x86_64-flutter-app/bundle/lib/librustdesk.so" "$DEBIAN_UPGRADE_CORE_SHA256"
    fi
    if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 8 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 7 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 4 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 1 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 2 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 9 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 5 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 3 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 10 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 11 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 12 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 13 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 14 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 15 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 16 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 17 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 18 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 19 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 20 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 21 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 22 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 23 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 24 ]; then
        local runtime=$PROJECT_STORAGE/online/candidates/debian-runtime/debian-runtime-candidate.tar.gz
        [ -d "${runtime%/*}" ] && [ ! -L "${runtime%/*}" ] \
            && [ "$(/usr/bin/readlink -f -- "${runtime%/*}")" = "${runtime%/*}" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "${runtime%/*}")" = "$HOST_UID:$HOST_GID:700" ] \
            && [ -f "$runtime" ] && [ ! -L "$runtime" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$runtime")" = "$HOST_UID:$HOST_GID:400:1:$DEBIAN_RUNTIME_CANDIDATE_ARCHIVE_SIZE" ] \
            || fail 'Debian installation input authority differs'
        verify_sha256 "$runtime" "$DEBIAN_RUNTIME_CANDIDATE_ARCHIVE_SHA256"
        /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$runtime"
        /usr/bin/sha256sum -- "$runtime"
        verify_committed_test_source "$SCRIPT_DIR/test-linux-debian-install.py"
        /usr/bin/sha256sum -- "$SCRIPT_DIR/test-linux-debian-install.py"
    fi
    if [ "$FLUTTER_ALLOCATOR" -eq 1 ]; then
        verify_committed_test_source "$SCRIPT_DIR/linux-viewer-allocator.c"
        /usr/bin/sha256sum -- "$SCRIPT_DIR/linux-viewer-allocator.c"
    fi
    if [ "$FLUTTER_HEAPTRACK" -eq 1 ]; then
        local profiler=$PROJECT_STORAGE/online/candidates/heaptrack/heaptrack-candidate.tar.gz
        [ "$FLUTTER_INSTALLED_SETTINGS" -eq 24 ] \
            && [ -d "${profiler%/*}" ] && [ ! -L "${profiler%/*}" ] \
            && [ "$(/usr/bin/readlink -f -- "${profiler%/*}")" = "${profiler%/*}" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "${profiler%/*}")" = "$HOST_UID:$HOST_GID:700" ] \
            && [ -f "$profiler" ] && [ ! -L "$profiler" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$profiler")" = "$HOST_UID:$HOST_GID:400:1:$HEAPTRACK_CANDIDATE_ARCHIVE_SIZE" ] \
            || fail 'allocation profiler input authority differs'
        verify_sha256 "$profiler" "$HEAPTRACK_CANDIDATE_ARCHIVE_SHA256"
        /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$profiler"
        /usr/bin/sha256sum -- "$profiler"
    fi
    if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 4 ]; then
        local agent=$PROJECT_STORAGE/online/candidates/polkit-agent/polkit-agent-candidate.tar.gz
        [ -d "${agent%/*}" ] && [ ! -L "${agent%/*}" ] \
            && [ "$(/usr/bin/readlink -f -- "${agent%/*}")" = "${agent%/*}" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "${agent%/*}")" = "$HOST_UID:$HOST_GID:700" ] \
            && [ -f "$agent" ] && [ ! -L "$agent" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$agent")" = "$HOST_UID:$HOST_GID:400:1:$POLKIT_AGENT_ARCHIVE_SIZE" ] \
            || fail 'installed graphical agent input authority differs'
        verify_sha256 "$agent" "$POLKIT_AGENT_ARCHIVE_SHA256"
        /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$agent"
        /usr/bin/sha256sum -- "$agent"
        verify_committed_test_source "$SCRIPT_DIR/linux-polkit-dialog-x11.c"
        /usr/bin/sha256sum -- "$SCRIPT_DIR/linux-polkit-dialog-x11.c"
    fi
    if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 6 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 7 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 4 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 1 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 2 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 8 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 9 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 5 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 3 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 10 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 11 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 12 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 13 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 14 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 15 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 16 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 17 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 18 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 19 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 20 ] \
       || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 21 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 22 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 23 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 24 ]; then
        # The current package constructor copies these inputs separately from
        # the retained app. The archive validator exact-matches their bytes.
        for file in DEBIAN/preinst DEBIAN/postinst DEBIAN/prerm DEBIAN/postrm rustdesk.service; do
            app_sources+=(":(exclude)res/$file")
            verify_committed_test_source "$REPO_ROOT/res/$file"
            /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$REPO_ROOT/res/$file"
            /usr/bin/sha256sum -- "$REPO_ROOT/res/$file"
        done
    fi
    git_closed -C "$REPO_ROOT" diff --quiet "$FLUTTER_APP_COMMIT" HEAD -- "${app_sources[@]}" \
        || fail 'installed settings app production sources differ from the current source'
    /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$archive"
    /usr/bin/sha256sum -- "$archive"
    for file in "${probe_root%/*/*}" "${probe_root%/*}"; do
        [ -d "$file" ] && [ ! -L "$file" ] \
            && [ "$(/usr/bin/readlink -f -- "$file")" = "$file" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$file")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'installed settings probe parent authority differs'
    done
    [ -d "$probe_root" ] && [ ! -L "$probe_root" ] \
        && [ "$(/usr/bin/readlink -f -- "$probe_root")" = "$probe_root" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$probe_root")" = "$HOST_UID:$HOST_GID:500" ] \
        || fail 'installed settings sealed probe directory authority differs'
    for file in "$probe_root/probe_client" "$probe_root/peer-manifest.json"; do
        [ -f "$file" ] && [ ! -L "$file" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$file")" = "$HOST_UID:$HOST_GID:400:1" ] \
            || fail 'installed settings probe input authority differs'
        /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$file"
    done
    [ "$(/usr/bin/stat -c '%s' -- "$probe_root/probe_client")" = "$INSTALLED_SETTINGS_PROBE_SIZE" ] \
        && [ "$(/usr/bin/stat -c '%s' -- "$probe_root/peer-manifest.json")" -le 8192 ] \
        || fail 'installed settings probe input size differs'
    verify_sha256 "$probe_root/probe_client" "$INSTALLED_SETTINGS_PROBE_SHA256"
    verify_sha256 "$probe_root/peer-manifest.json" "$INSTALLED_SETTINGS_PROBE_MANIFEST_SHA256"
    /usr/bin/sha256sum -- "$probe_root/probe_client" "$probe_root/peer-manifest.json"
    for file in test-linux-installed-settings.py linux-installed-settings-x11.c \
        test-linux-service-receiver-native.py test-linux-logind-session-selection.py; do
        verify_committed_test_source "$SCRIPT_DIR/$file"
        /usr/bin/sha256sum -- "$SCRIPT_DIR/$file"
    done
    if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 10 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 11 ]; then
        for file in test-linux-installed-camera.py flutter-peer-camera.py flutter-peer-presentation-x11.c; do
            verify_committed_test_source "$SCRIPT_DIR/$file"
            /usr/bin/sha256sum -- "$SCRIPT_DIR/$file"
        done
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 12 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 13 ] \
         || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 14 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 15 ] \
         || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 16 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 17 ] \
         || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 18 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 19 ] \
         || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 20 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 21 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 22 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 23 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 24 ]; then
        for file in test-linux-installed-remote.py flutter-peer-netem.py flutter-peer-source-x11.c flutter-peer-presentation-x11.c; do
            verify_committed_test_source "$SCRIPT_DIR/$file"
            /usr/bin/sha256sum -- "$SCRIPT_DIR/$file"
        done
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 20 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 21 ]; then
            verify_committed_test_source "$SCRIPT_DIR/flutter-peer-soak.py"
            /usr/bin/sha256sum -- "$SCRIPT_DIR/flutter-peer-soak.py"
        fi
    fi
}

ANDROID_OWNER_KOTLIN_JARS=()
append_android_owner_kotlin_jar() {
    local group=$1 artifact=$2 version=$3 extension=${4:-jar} root
    local -a matches=()
    root="$ONLINE_INPUTS/gradle-home/caches/modules-2/files-2.1/$group/$artifact/$version"
    [ -d "$root" ] && [ ! -L "$root" ] \
        || fail "focused Android owner-state artifact root is absent: $group:$artifact:$version"
    mapfile -t matches < <(/usr/bin/find "$root" -mindepth 2 -maxdepth 2 -type f \
        -name "$artifact-$version.$extension" -print | LC_ALL=C /usr/bin/sort)
    [ "${#matches[@]}" -eq 1 ] \
        || fail "expected one focused Android owner-state artifact: $group:$artifact:$version"
    ANDROID_OWNER_KOTLIN_JARS+=("${matches[0]}")
}
if [ "$MODE" = android-owner-tests ]; then
    append_android_owner_kotlin_jar org.jetbrains.kotlin kotlin-compiler-embeddable "$ANDROID_KOTLIN_VERSION"
    append_android_owner_kotlin_jar org.jetbrains.kotlin kotlin-stdlib "$ANDROID_KOTLIN_STDLIB_VERSION"
    append_android_owner_kotlin_jar org.jetbrains.kotlin kotlin-script-runtime "$ANDROID_KOTLIN_VERSION"
    append_android_owner_kotlin_jar org.jetbrains.kotlin kotlin-reflect "$ANDROID_KOTLIN_COMPILER_REFLECT_VERSION"
    append_android_owner_kotlin_jar org.jetbrains.kotlin kotlin-daemon-embeddable "$ANDROID_KOTLIN_VERSION"
    append_android_owner_kotlin_jar org.jetbrains.intellij.deps trove4j "$ANDROID_KOTLIN_COMPILER_TROVE_VERSION"
    append_android_owner_kotlin_jar org.jetbrains.kotlinx kotlinx-coroutines-core-jvm "$ANDROID_KOTLIN_COMPILER_COROUTINES_VERSION"
    append_android_owner_kotlin_jar org.jetbrains annotations "$ANDROID_KOTLIN_COMPILER_ANNOTATIONS_VERSION"
fi
readonly -a ANDROID_OWNER_KOTLIN_JARS

process_stat_fields() {
    local pid record suffix
    local -a fields
    [ "$#" -eq 1 ] || return 1
    pid=$1
    [[ "$pid" =~ ^[1-9][0-9]*$ ]] || return 1
    record=$(<"/proc/$pid/stat") || return 1
    [ "${#record}" -le 4096 ] || return 1
    [[ "$record" == "$pid ("*") "* ]] || return 1
    # comm is unescaped; only the final closing parenthesis starts the fixed fields.
    suffix=${record##*) }
    [[ "$suffix" != *$'\n'* && "$suffix" != *$'\r'* ]] || return 1
    IFS=' ' read -r -a fields <<<"$suffix"
    [ "${#fields[@]}" -ge 20 ] || return 1
    [[ "${fields[0]}" =~ ^[RSDZTWtXxIKP]$ ]] \
        && [[ "${fields[19]}" =~ ^[0-9]+$ ]] || return 1
    printf '%s %s\n' "${fields[0]}" "${fields[19]}"
}

process_start_time() {
    local fields
    [ "$#" -eq 1 ] || return 1
    fields=$(process_stat_fields "$1") || return 1
    printf '%s\n' "${fields#* }"
}

is_live_process_generation() {
    local fields
    [ "$#" -eq 2 ] || return 1
    fields=$(process_stat_fields "$1") || return 1
    [ "${fields#* }" = "$2" ] && [ "${fields%% *}" != Z ]
}

is_exact_vm_process() {
    [ -n "$VM_PID" ] && [ -n "$VM_START" ] \
        && [ -r "/proc/$VM_PID/stat" ] \
        && [ "$(process_start_time "$VM_PID" 2>/dev/null)" = "$VM_START" ] \
        && [ "$(/usr/bin/readlink -f "/proc/$VM_PID/exe" 2>/dev/null)" = \
             /usr/bin/qemu-system-x86_64 ]
}

is_exact_vm_owner_process() {
    [ -n "$VM_OWNER_PID" ] && [ -n "$VM_OWNER_START" ] \
        && [ -r "/proc/$VM_OWNER_PID/stat" ] \
        && [ "$(process_start_time "$VM_OWNER_PID" 2>/dev/null)" = "$VM_OWNER_START" ] \
        && [ "$(/usr/bin/readlink -f "/proc/$VM_OWNER_PID/exe" 2>/dev/null)" = \
             /usr/bin/timeout ]
}

is_exact_capture_process() {
    local pid=${1:-$CAPTURE_PID} start=${2:-$CAPTURE_START}
    [ -n "$pid" ] && [ -n "$start" ] \
        && [ -r "/proc/$pid/stat" ] \
        && [ "$(process_start_time "$pid" 2>/dev/null)" = "$start" ] \
        && [ "$(/usr/bin/readlink -f "/proc/$pid/exe" 2>/dev/null)" = \
             "$(/usr/bin/readlink -f /usr/bin/python3)" ]
}

is_exact_virtiofsd_process() {
    [ "$#" -eq 2 ] || return 1
    local pid=$1 start=$2
    [ -n "$pid" ] && [ -n "$start" ] \
        && [ -n "$VIRTIOFSD_BINARY" ] \
        && is_live_process_generation "$pid" "$start" 2>/dev/null \
        && [ "$(/usr/bin/readlink -f "/proc/$pid/exe" 2>/dev/null)" = \
             "$VIRTIOFSD_BINARY" ]
}

is_owned_virtiofsd_generation() {
    [ "$#" -eq 2 ] || return 1
    local pid=$1 start=$2 executable
    [ -n "$pid" ] && [ -n "$start" ] \
        && [ -n "$VIRTIOFSD_BINARY" ] \
        && is_live_process_generation "$pid" "$start" 2>/dev/null \
        || return 1
    executable="$(/usr/bin/readlink -f "/proc/$pid/exe" 2>/dev/null)" \
        || return 1
    [ "$executable" = "$VIRTIOFSD_BINARY" ] \
        || [ "$executable" = "$(/usr/bin/readlink -f /usr/bin/python3)" ]
}

virtiofsd_seccomp_enforced() {
    [ "$#" -eq 2 ] || return 1
    local pid=$1 start=$2 task_status task_count=0
    is_exact_virtiofsd_process "$pid" "$start" || return 1
    for task_status in /proc/"$pid"/task/[0-9]*/status; do
        [ -r "$task_status" ] || return 1
        [ "$(/usr/bin/awk '/^Seccomp:/ { print $2 }' "$task_status" 2>/dev/null)" = 2 ] \
            || return 1
        task_count=$((task_count + 1))
    done
    [ "$task_count" -ge 1 ]
}

terminate_owned_virtiofsd_generation() {
    [ "$#" -eq 2 ] || return 1
    local pid=$1 start=$2 signal attempt fields
    [ -r "/proc/$pid/stat" ] || return 0
    fields=$(process_stat_fields "$pid" 2>/dev/null) || return 1
    [ "${fields#* }" = "$start" ] && [ "${fields%% *}" != Z ] || return 0
    is_owned_virtiofsd_generation "$pid" "$start" || return 1
    for signal in TERM KILL; do
        /usr/bin/kill -"$signal" "$pid" 2>/dev/null || return 1
        for attempt in $(/usr/bin/seq 1 100); do
            [ -r "/proc/$pid/stat" ] || return 0
            fields=$(process_stat_fields "$pid" 2>/dev/null) || return 1
            [ "${fields#* }" = "$start" ] && [ "${fields%% *}" != Z ] || return 0
            is_owned_virtiofsd_generation "$pid" "$start" || return 1
            /usr/bin/sleep 0.01
        done
    done
    return 1
}

start_virtiofsd() {
    [ "$#" -eq 5 ] || fail 'internal virtiofsd launch argument count differs'
    local authority=$1 shared_dir=$2 shared_identity=$3 socket=$4 log=$5
    local index pid start receipt ready=0
    vm_bound /usr/bin/python3 -I -S "$VIRTIOFSD_LAUNCHER" \
        --binary "$VIRTIOFSD_BINARY" \
        --binary-sha256 "$SHA256_VERIFIER_VM_VIRTIOFSD_BINARY" \
        --authority "$authority" \
        --shared-dir "$shared_dir" --shared-identity "$shared_identity" \
        --socket "$socket" --uid "$HOST_UID" --gid "$HOST_GID" \
        >"$log" 2>&1 &
    pid=$!
    index=${#VIRTIOFSD_PIDS[@]}
    VIRTIOFSD_PIDS[index]=$pid
    VIRTIOFSD_STARTS[index]=
    VIRTIOFSD_LOGS[index]=$log
    VIRTIOFS_SOCKETS[index]=$socket
    start="$(process_start_time "$pid")" \
        || fail "cannot record the $authority virtiofsd generation"
    VIRTIOFSD_STARTS[index]=$start
    for _ in $(/usr/bin/seq 1 600); do
        if is_exact_virtiofsd_process "$pid" "$start" \
           && verify_private_socket "$socket" \
           && [ "$(/usr/bin/awk '/^NoNewPrivs:/ { print $2 }' "/proc/$pid/status")" = 1 ]; then
            ready=1
            break
        fi
        # The child can still be the launching shell before Python execs the
        # confined exporter. Keep waiting only while this exact child lives.
        is_live_process_generation "$pid" "$start" || break
        /usr/bin/sleep 0.05
    done
    [ "$ready" -eq 1 ] \
        || { /usr/bin/tail -n 120 "$log" >&2; fail "$authority virtiofsd did not become ready"; }
    [ "$(/usr/bin/awk '/^Uid:/ { print $2":"$3":"$4":"$5 }' "/proc/$pid/status")" = \
      "$HOST_UID:$HOST_UID:$HOST_UID:$HOST_UID" ] \
        && [ "$(/usr/bin/awk '/^Gid:/ { print $2":"$3":"$4":"$5 }' "/proc/$pid/status")" = \
             "$HOST_GID:$HOST_GID:$HOST_GID:$HOST_GID" ] \
        || fail "$authority virtiofsd process identity differs"
    receipt="$(/usr/bin/grep '^VIRTIOFSD_LANDLOCK=' "$log")" \
        || fail "$authority virtiofsd Landlock receipt is absent"
    [[ "$receipt" =~ ^VIRTIOFSD_LANDLOCK=pass\ abi=([0-9]+)\ uid=$HOST_UID\ gid=$HOST_GID\ filesystem=$authority-only\ tcp=denied\ socket=prebound\ seccomp=kill$ ]] \
        && [ "${BASH_REMATCH[1]}" -ge 8 ] \
        || fail "$authority virtiofsd Landlock receipt differs"
}

terminate_exact_vm_process() {
    local signal attempt
    is_exact_vm_process || return 0
    for signal in TERM KILL; do
        kill -"$signal" "$VM_PID" 2>/dev/null || return 1
        for attempt in $(/usr/bin/seq 1 100); do
            is_exact_vm_process || return 0
            /usr/bin/sleep 0.01
        done
    done
    ! is_exact_vm_process
}

capture_listeners() {
    LC_ALL=C /usr/bin/ss -H -lntu \
        | LC_ALL=C /usr/bin/awk \
            'NF != 6 || ($1 != "tcp" && $1 != "udp") { exit 1 } { print $1, $5 }' \
        | LC_ALL=C /usr/bin/sort -u
}

report_listener_delta() {
    [ "$#" -eq 2 ] || fail 'listener observation argument count differs'
    local phase=$1 snapshot
    case "$phase" in
        before) snapshot=$LISTENERS_BEFORE ;;
        during) snapshot=$LISTENERS_DURING ;;
        after) snapshot=$LISTENERS_AFTER ;;
        *) fail 'listener observation phase differs' ;;
    esac
    LISTENER_OBSERVATION_NUMBER=$((LISTENER_OBSERVATION_NUMBER + 1))
    /usr/bin/python3 -I -S - "$RUN_ROOT" "$RUN" "$RUN_ID" "$MODE" \
        "$LISTENER_OBSERVATION_NUMBER" "$phase" "$LISTENERS_BEFORE" "$snapshot" "$2" "$OUTER_SOURCE" <<'PY' || return 1
import base64, hashlib, json, os, re, stat, sys
from pathlib import Path

root, run, identity, mode, number, phase, baseline, snapshot, delta, source = sys.argv[1:]
assert os.geteuid() != 0 and os.getegid() != 0
assert re.fullmatch(r'[a-z0-9-]+', mode) and number.isdecimal() and 1 <= int(number) <= 8
assert phase in ('before', 'during', 'after') and Path(run).parent == Path(root)
assert re.fullmatch(r'run\.[A-Za-z0-9]{10}', Path(run).name)
flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK
parent = os.open(root, flags | os.O_DIRECTORY)
workspace = os.open(Path(run).name, flags | os.O_DIRECTORY, dir_fd=parent)
try:
    for descriptor in (parent, workspace):
        metadata = os.fstat(descriptor)
        assert (metadata.st_uid, metadata.st_gid, stat.S_IMODE(metadata.st_mode)) == (os.geteuid(), os.getegid(), 0o700)
    metadata = os.fstat(workspace)
    assert identity == f'{metadata.st_dev}:{metadata.st_ino}'

    def read(path):
        assert Path(path).parent == Path(run)
        descriptor = os.open(Path(path).name, flags, dir_fd=workspace)
        try:
            before = os.fstat(descriptor)
            assert stat.S_ISREG(before.st_mode) and before.st_nlink == 1
            assert (before.st_uid, before.st_gid, stat.S_IMODE(before.st_mode)) == (os.geteuid(), os.getegid(), 0o600)
            assert before.st_size <= 1048576
            with os.fdopen(os.dup(descriptor), 'rb') as stream:
                data = stream.read(1048577)
            after = os.fstat(descriptor)
            assert (before.st_dev, before.st_ino, before.st_mode, before.st_uid, before.st_gid,
                    before.st_nlink, before.st_size, before.st_mtime_ns, before.st_ctime_ns) == (
                    after.st_dev, after.st_ino, after.st_mode, after.st_uid, after.st_gid,
                    after.st_nlink, after.st_size, after.st_mtime_ns, after.st_ctime_ns)
            assert len(data) == before.st_size
            lines = data.splitlines(keepends=True)
            assert lines == sorted(set(lines))
            assert all(line.endswith(b'\n') and len(parts := line.split()) == 2 and parts[0] in (b'tcp', b'udp') for line in lines)
            return data, lines
        finally:
            os.close(descriptor)

    before, old = read(baseline)
    current, observed = (before, old) if baseline == snapshot else read(snapshot)
    added = b''.join(sorted(set(observed) - set(old)))
    removed = b''.join(sorted(set(old) - set(observed)))
    assert (phase == 'before' and not delta and not added) or (phase != 'before' and read(delta)[0] == added)
    descriptor = os.open(source, flags)
    with os.fdopen(descriptor, 'rb') as stream:
        metadata = os.fstat(stream.fileno())
        assert stat.S_ISREG(metadata.st_mode) and metadata.st_nlink == 1
        assert metadata.st_uid == os.geteuid() and not metadata.st_mode & 0o022 and metadata.st_size <= 1048576
        source_bytes = stream.read(1048577)
        assert len(source_bytes) == metadata.st_size
        source_sha = hashlib.sha256(source_bytes).hexdigest()
    def record(data):
        return dict(bytes=len(data), sha256=hashlib.sha256(data).hexdigest(), base64=base64.b64encode(data).decode('ascii'))
    document = dict(version=1, phase=phase, sequence=int(number), run=Path(run).name,
                    run_identity=identity, entry_sha256=source_sha, ownership='unattributed',
                    inventory='protocol-endpoint-only', baseline=record(before), snapshot=record(current),
                    added=record(added), removed=record(removed))
    data = (json.dumps(document, sort_keys=True) + '\n').encode()
    assert len(data) <= 8388608
    name = f'{mode}-{Path(run).name}.listeners.{number}-{phase}.json'
    descriptor = os.open(name, os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC, 0o400, dir_fd=parent)
    try:
        with os.fdopen(os.dup(descriptor), 'wb') as stream:
            stream.write(data)
            stream.flush()
        os.fsync(descriptor)
        os.lseek(descriptor, 0, os.SEEK_SET)
        with os.fdopen(os.dup(descriptor), 'rb') as stream:
            assert stream.read(8388609) == data
        metadata = os.fstat(descriptor)
        assert metadata.st_nlink == 1 and stat.S_IMODE(metadata.st_mode) == 0o400 and metadata.st_size == len(data)
        os.fsync(parent)
    finally:
        os.close(descriptor)
    print(f'VERIFIER_VM_HOST_LISTENER_EVIDENCE=retained phase={phase} path={Path(root) / name} bytes={len(data)} sha256={hashlib.sha256(data).hexdigest()} added={len(added.splitlines())} removed={len(removed.splitlines())}')
finally:
    os.close(workspace)
    os.close(parent)
PY
    if [ "$phase" = before ]; then return; fi
    printf 'VERIFIER_VM_HOST_ENDPOINT_DELTA=unattributed phase=%s added=%s\n' \
        "$phase" "$(/usr/bin/wc -l <"$2")"
}

capture_final_listeners() {
    capture_listeners >"$LISTENERS_AFTER" || return 1
    /usr/bin/comm -13 "$LISTENERS_BEFORE" "$LISTENERS_AFTER" >"$NEW_AFTER" || return 1
    report_listener_delta after "$NEW_AFTER" || return 1
    LISTENER_AFTER_RECORDED=1
}

flutter_peer_input_inventory() {
    local -a directories=(
        "$ONLINE_INPUTS"
        "$FLUTTER_PEER_PUB_CACHE_ROOT"
        "$CARGO_VENDOR_ROOT"
        "$ONLINE_INPUTS/vcpkg/installed/x64-linux"
        "$ONLINE_INPUTS/xvfb-debs"
        "$ONLINE_INPUTS/atspi-debs"
    )
    if [ "$FLUTTER_PEER_CANDIDATE" -eq 1 ]; then
        directories=(
            "$FLUTTER_PEER_CANDIDATE_ROOT"
            "$FLUTTER_PEER_CANDIDATE_PUB_ROOT"
            "${directories[@]}"
        )
    fi
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "${directories[@]}"
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$RUST_TEST_ARCHIVE" "$FLUTTER_PEER_FLUTTER_ARCHIVE" "$LLVM_TEST_ARCHIVE" \
        "$CARGO_VENDOR_CONFIG" "$FRB_CODEGEN" "$DEB_BUILDER_ARCHIVE" \
        "$DEV_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
    /usr/bin/sha256sum -- "$RUST_TEST_ARCHIVE" "$FLUTTER_PEER_FLUTTER_ARCHIVE" \
        "$LLVM_TEST_ARCHIVE" "$CARGO_VENDOR_CONFIG" "$FRB_CODEGEN" \
        "$DEB_BUILDER_ARCHIVE" "$DEV_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
}

flutter_model_input_inventory() {
    local -a directories=("$SEALED_INPUT_ROOT" "$ONLINE_INPUTS" "$FLUTTER_MODEL_PUB_ROOT" "$FLUTTER_MODEL_PUB_CACHE")
    local -a files=("$FLUTTER_MODEL_ARCHIVE" "$DEB_BUILDER_ARCHIVE" "$VIRTIOFSD_PACKAGE")
    if [[ "$FLUTTER_TEST_PROFILE" = models || "$FLUTTER_TEST_PROFILE" = connect-password || "$FLUTTER_TEST_PROFILE" = credential-dialog || "$FLUTTER_TEST_PROFILE" = terminal-output || "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = cm-duration || "$FLUTTER_TEST_PROFILE" = desktop-theme || "$FLUTTER_TEST_PROFILE" = peer-data || "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = file-search || "$FLUTTER_TEST_PROFILE" = file-columns || "$FLUTTER_TEST_PROFILE" = screenshot-save || "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes || "$FLUTTER_TEST_PROFILE" = floating-position || "$FLUTTER_TEST_PROFILE" = virtual-joystick || "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons || "$FLUTTER_TEST_PROFILE" = restart-dialog || "$FLUTTER_TEST_PROFILE" = custom-scale || "$FLUTTER_TEST_PROFILE" = trackpad-speed || "$FLUTTER_TEST_PROFILE" = audio-input || "$FLUTTER_TEST_PROFILE" = reconnect || "$FLUTTER_TEST_PROFILE" = connection-page || "$FLUTTER_TEST_PROFILE" = status-refresh || "$FLUTTER_TEST_PROFILE" = credential-badge || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = tab-selection || "$FLUTTER_TEST_PROFILE" = file-navigation || "$FLUTTER_TEST_PROFILE" = directory-ordering || "$FLUTTER_TEST_PROFILE" = modifier-release || "$FLUTTER_TEST_PROFILE" = auto-disconnect || "$FLUTTER_TEST_PROFILE" = combo-box || "$FLUTTER_TEST_PROFILE" = image-quality ]]; then
        directories+=("$CARGO_VENDOR_ROOT")
        files+=("$RUST_TEST_ARCHIVE" "$LLVM_TEST_ARCHIVE" "$CARGO_VENDOR_CONFIG" "$FRB_CODEGEN")
    fi
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "${directories[@]}"
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "${files[@]}"
    /usr/bin/sha256sum -- "${files[@]}"
}

android_owner_input_inventory() {
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS" "$ONLINE_INPUTS/gradle-home"
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$ANDROID_BUILDER_ARCHIVE" "$VIRTIOFSD_PACKAGE" \
        "${ANDROID_OWNER_KOTLIN_JARS[@]}"
    /usr/bin/sha256sum -- "$ANDROID_BUILDER_ARCHIVE" "$VIRTIOFSD_PACKAGE" \
        "${ANDROID_OWNER_KOTLIN_JARS[@]}"
}

[ -f "$BASE_METADATA_SOURCE" ] && [ ! -L "$BASE_METADATA_SOURCE" ] \
    || fail 'Debian verifier-VM base admission source is absent or ambiguous'
base_metadata_source_before="$(/usr/bin/sha256sum "$BASE_METADATA_SOURCE")"
source "$BASE_METADATA_SOURCE"

verify_committed_test_source() {
    local source=$1 relative expected actual
    source="$(/usr/bin/readlink -f -- "$source")" \
        || fail 'cannot resolve the focused-test source path'
    [[ "$source" == "$REPO_ROOT/"* ]] \
        || fail "focused-test source is outside the repository: $source"
    relative=${source#"$REPO_ROOT/"}
    expected="$(git_closed -C "$REPO_ROOT" cat-file blob "$FOCUSED_TEST_COMMIT:$relative" \
        | /usr/bin/sha256sum | /usr/bin/awk '{ print $1 }')" \
        || fail "cannot resolve committed focused-test source: $relative"
    actual="$(/usr/bin/sha256sum "$source" | /usr/bin/awk '{ print $1 }')" \
        || fail "cannot digest focused-test source: $relative"
    [ "$actual" = "$expected" ] || fail "focused-test source differs from committed bytes: $relative"
}

android_frame_input_inventory() {
    local file name size digest url extra count=0
    local -a files=(
        "$SCRIPT_DIR/android-emulator-frame.py" "$SCRIPT_DIR/flutter-peer-source-x11.c"
        "$SCRIPT_DIR/android-peer-soak.py"
        "$SCRIPT_DIR/x11-frame-oracle.h" "$SCRIPT_DIR/test-x11-frame-oracle.c"
        "$SCRIPT_DIR/flutter-peer-presentation-x11.c"
        "$SCRIPT_DIR/flutter-peer-native-components.h"
        "$SCRIPT_DIR/flutter-peer-wakelock.h" "$SCRIPT_DIR/flutter-peer-recent-search.h"
        "$SCRIPT_DIR/test-android-frame-native.py" "$SCRIPT_DIR/smoke-xvfb-prepare.sh"
        "$SCRIPT_DIR/build-x11-frame-source.py"
        "$SCRIPT_DIR/smoke-xvfb-packages.tsv" "$SCRIPT_DIR/smoke-xvfb-files.tsv"
        "$DEV_CHECK_IMAGE_ARCHIVE"
    )
    if [ "$MODE" = x11-display-tests ]; then
        files+=("$SCRIPT_DIR/test-x11-display-native.py" "$SCRIPT_DIR/test-x11-display.rs"
            "$SCRIPT_DIR/test-linux-cursor-image.py" "$SCRIPT_DIR/test-linux-cursor-image.cc"
            "$REPO_ROOT/flutter/third_party/flutter_custom_cursor/linux/flutter_custom_cursor_plugin.cc"
            "$SCRIPT_DIR/test-x11-monitor-topology.c"
            "$SCRIPT_DIR/test-x11-thread-context.rs"
            "$SCRIPT_DIR/fixtures/x11-thread-context-before-retry.rs"
            "$SCRIPT_DIR/test-x11-enigo-route.rs"
            "$SCRIPT_DIR/test-x11-enigo-cleanup.c"
            "$SCRIPT_DIR/test-x11-text-observer.c"
            "$SCRIPT_DIR/test-xdo-keymap-lifetime.c"
            "$SCRIPT_DIR/test-xdo-mouse-modifiers.c"
            "$SCRIPT_DIR/test-xdo-scratch-key.c"
            "$SCRIPT_DIR/test-xdo-constructor.c"
            "$SCRIPT_DIR/test-xdo-input-state.c"
            "$SCRIPT_DIR/verify-debian-package-authority.py"
            "$REPO_ROOT/libs/libxdo-sys-stub/native/build.py"
            "$REPO_ROOT/libs/libxdo-sys-stub/native/xdo.c"
            "$REPO_ROOT/libs/libxdo-sys-stub/native/xdo.h"
            "$REPO_ROOT/libs/libxdo-sys-stub/native/xdo_version.h"
            "$REPO_ROOT/libs/libxdo-sys-stub/native/COPYRIGHT"
            "$REPO_ROOT/libs/libxdo-sys-stub/native/SOURCE.txt"
            "$REPO_ROOT/libs/enigo/src/lib.rs"
            "$REPO_ROOT/libs/enigo/src/keyboard_state.rs"
            "$REPO_ROOT/libs/enigo/src/linux/xdo.rs"
            "$CARGO_VENDOR_ROOT/log-0.4.22/.cargo-checksum.json"
            "$CARGO_VENDOR_ROOT/log-0.4.22/src/lib.rs"
            "$CARGO_VENDOR_ROOT/log-0.4.22/src/macros.rs"
            "$CARGO_VENDOR_ROOT/log-0.4.22/src/__private_api.rs"
            "$CARGO_VENDOR_ROOT/log-0.4.22/src/serde.rs"
            "$SCRIPT_DIR/test-x11-window-focus.rs" "$SCRIPT_DIR/test-x11-window-focus.c"
            "$SCRIPT_DIR/test-x11-focus-lifecycle.rs"
            "$SCRIPT_DIR/fixtures/x11-window-focus-before-deadline.rs"
            "$SCRIPT_DIR/fixtures/x11-focus-auth-before-bounded-file.rs"
            "$REPO_ROOT/src/platform/linux.rs" "$REPO_ROOT/src/platform/linux/native_context.rs"
            "$REPO_ROOT/src/platform/linux/x11_context.rs"
            "$REPO_ROOT/src/platform/linux/x11_cursor.rs" "$REPO_ROOT/src/platform/mod.rs"
            "$REPO_ROOT/src/platform/macos/cursor_snapshot.rs" "$REPO_ROOT/src/platform/macos.rs"
            "$REPO_ROOT/src/server/input_service.rs"
            "$REPO_ROOT/libs/hbb_common/src/platform/mod.rs"
            "$REPO_ROOT/libs/hbb_common/src/platform/x11_display.rs"
            "$REPO_ROOT/src/platform/linux/window_focus.rs"
            "$REPO_ROOT/src/platform/linux/window_focus_deadline.rs"
            "$REPO_ROOT/src/platform/linux/window_focus_auth.rs"
            "$SCRIPT_DIR/fixtures/x11-display-iter-before.rs"
            "$SCRIPT_DIR/fixtures/x11-server-before-local-route.rs"
            "$REPO_ROOT/libs/scrap/src/x11/iter.rs" "$REPO_ROOT/libs/scrap/src/x11/ffi.rs"
            "$REPO_ROOT/libs/scrap/src/x11/server.rs" "$REPO_ROOT/libs/scrap/src/x11/display.rs"
            "$REPO_ROOT/libs/scrap/src/x11/capturer.rs"
            "$REPO_ROOT/libs/scrap/src/common/x11.rs"
            "$REPO_ROOT/libs/scrap/src/common/frame_compare.rs")
        verify_sha256 "$CARGO_VENDOR_ROOT/log-0.4.22/.cargo-checksum.json" \
            eface4bae11ea2b6ba81ed2b07f0705d076456e4a61e2ca7409bb5649ce0c894
        if [ "$X11_CLIPBOARD_ONLY" -eq 0 ]; then
            files+=("$SCRIPT_DIR/test-xdo-loader-native.py" "$SCRIPT_DIR/test-xdo-loader.rs"
                "$SCRIPT_DIR/stage-debian-systemd-runtime-libs.sh"
                "$SCRIPT_DIR/test-xdo-enigo.rs" "$REPO_ROOT/libs/enigo/src/linux/mod.rs"
                "$REPO_ROOT/libs/enigo/src/linux/nix_impl.rs"
                "$SCRIPT_DIR/fixtures/xdo-loader-common.rs" "$SCRIPT_DIR/xdo-loader-inputs.txt"
                "$SCRIPT_DIR/fixtures/xdo-input-exports.txt"
                "$SCRIPT_DIR/fixtures/xdo-retired-apis.txt"
                "$REPO_ROOT/libs/libxdo-sys-stub/src/lib.rs" "$REPO_ROOT/Cargo.lock")
            local loader_package loader_expected loader_extra
            while read -r loader_package loader_expected loader_extra; do
                [[ "$loader_package" == \#* ]] && continue
                [[ "$loader_package" =~ ^[A-Za-z0-9._-]+$ ]] \
                    && [[ "$loader_expected" =~ ^[0-9a-f]{64}$ ]] && [ -z "$loader_extra" ] \
                    || fail 'XDO loader dependency record differs'
                file="$CARGO_VENDOR_ROOT/$loader_package/.cargo-checksum.json"
                verify_sha256 "$file" "$loader_expected"
                files+=("$file")
            done <"$SCRIPT_DIR/xdo-loader-inputs.txt"
        fi
    fi
    if [ "$X11_CLIPBOARD_ONLY" -eq 1 ]; then
        files+=("$SCRIPT_DIR/test-native-clipboard-listener.py" "$SCRIPT_DIR/test-native-clipboard-listener.rs"
            "$SCRIPT_DIR/test-native-clipboard-authority-lifetime.rs"
            "$SCRIPT_DIR/fixtures/clipboard-error-before-stop.rs" "$SCRIPT_DIR/clipboard-listener-inputs.txt"
            "$REPO_ROOT/src/clipboard.rs" "$REPO_ROOT/Cargo.lock" "$REPO_ROOT/Cargo.toml")
        local package expected extra_field
        while read -r package expected extra_field; do
            [[ "$package" == \#* ]] && continue
            [[ "$package" =~ ^[A-Za-z0-9._-]+$ ]] && [[ "$expected" =~ ^[0-9a-f]{64}$ ]] \
                && [ -z "$extra_field" ] || fail 'clipboard dependency record differs'
            file="$CARGO_VENDOR_ROOT/$package/.cargo-checksum.json"
            verify_sha256 "$file" "$expected"
            files+=("$file")
        done <"$SCRIPT_DIR/clipboard-listener-inputs.txt"
    fi
    while IFS=$'\t' read -r name size digest url extra; do
        [ -n "$name" ] || continue
        [[ "$name" == \#* ]] && continue
        [[ "$name" =~ ^[a-z0-9][a-z0-9-]*$ ]] && [ -z "$extra" ] \
            || fail 'Android frame-test package record differs'
        file="$ONLINE_INPUTS/xvfb-debs/$name.deb"
        [ -f "$file" ] && [ ! -L "$file" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$file")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail 'Android frame-test package authority differs'
        verify_sha256 "$file" "$digest"
        files+=("$file")
        count=$((count + 1))
    done <"$SCRIPT_DIR/smoke-xvfb-packages.tsv"
    [ "$count" -eq 7 ] \
        && [ "$(/usr/bin/find "$ONLINE_INPUTS/xvfb-debs" -mindepth 1 -maxdepth 1 -printf x)" = xxxxxxx ] \
        || fail 'Android frame-test package closure differs'
    for file in "${files[@]}"; do
        [ -f "$file" ] && [ ! -L "$file" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%h' -- "$file")" = "$HOST_UID:$HOST_GID:1" ] \
            || fail 'Android frame-test input owner or type differs'
        if [[ "$file" == "$REPO_ROOT/"* ]] && [[ "$file" != "$ONLINE_INPUTS/"* ]]; then
            verify_committed_test_source "$file"
        fi
    done
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "${files[@]}"
    /usr/bin/sha256sum -- "${files[@]}"
}

android_emulator_input_inventory() {
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- \
        "$SEALED_INPUT_ROOT" "$PROJECT_STORAGE/online/candidates" \
        "$ANDROID_EMULATOR_CANDIDATE_ROOT" "$ONLINE_INPUTS" \
        "$ANDROID_EMULATOR_FLUTTER_MAVEN" \
        "$ONLINE_INPUTS/android-sdk" "$ONLINE_INPUTS/android-sdk/platform-tools" \
        "$ANDROID_EMULATOR_CANDIDATE_ROOT/vcpkg" \
        "$ANDROID_EMULATOR_CANDIDATE_ROOT/vcpkg/installed" \
        "$ANDROID_EMULATOR_X86_VCPKG"
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$ANDROID_EMULATOR_ARCHIVE" "$ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE" \
        "$ANDROID_EMULATOR_X86_STD" "$ANDROID_EMULATOR_ADB" \
        "$DEV_CHECK_IMAGE_ARCHIVE" "$ANDROID_BUILDER_ARCHIVE" \
        "$ANDROID_EMULATOR_FLUTTER_EMBEDDING_JAR" \
        "$ANDROID_EMULATOR_FLUTTER_EMBEDDING_POM" \
        "$ANDROID_EMULATOR_FLUTTER_X86_64_JAR" \
        "$ANDROID_EMULATOR_FLUTTER_X86_64_POM" \
        "$VIRTIOFSD_PACKAGE"
    /usr/bin/sha256sum -- \
        "$ANDROID_EMULATOR_ARCHIVE" "$ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE" \
        "$ANDROID_EMULATOR_X86_STD" "$ANDROID_EMULATOR_ADB" \
        "$DEV_CHECK_IMAGE_ARCHIVE" "$ANDROID_BUILDER_ARCHIVE" \
        "$ANDROID_EMULATOR_FLUTTER_EMBEDDING_JAR" \
        "$ANDROID_EMULATOR_FLUTTER_EMBEDDING_POM" \
        "$ANDROID_EMULATOR_FLUTTER_X86_64_JAR" \
        "$ANDROID_EMULATOR_FLUTTER_X86_64_POM" \
        "$VIRTIOFSD_PACKAGE"
    /usr/bin/find "$ANDROID_EMULATOR_X86_VCPKG" -mindepth 1 -type d \
        -printf '%p\0' | LC_ALL=C /usr/bin/sort -z \
        | /usr/bin/xargs -0 -r /usr/bin/stat -c '%d:%i:%u:%g:%a'
    /usr/bin/find "$ANDROID_EMULATOR_X86_VCPKG" -type f -printf '%p\0' \
        | LC_ALL=C /usr/bin/sort -z \
        | /usr/bin/xargs -0 -r /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s'
    /usr/bin/find "$ANDROID_EMULATOR_X86_VCPKG" -type f -printf '%p\0' \
        | LC_ALL=C /usr/bin/sort -z \
        | /usr/bin/xargs -0 -r /usr/bin/sha256sum
}

android_emulator_runtime_input_inventory() {
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- \
        "$SEALED_INPUT_ROOT" "$PROJECT_STORAGE/online/candidates" \
        "$ANDROID_EMULATOR_CANDIDATE_ROOT" "$ONLINE_INPUTS" \
        "$ONLINE_INPUTS/android-sdk" "$ONLINE_INPUTS/android-sdk/platform-tools" \
        "$CARGO_VENDOR_ROOT" "$ONLINE_INPUTS/gradle-home" \
        "$ONLINE_INPUTS/xvfb-debs"
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$ANDROID_EMULATOR_ARCHIVE" "$ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE" \
        "$ANDROID_EMULATOR_ADB" "$DEV_CHECK_IMAGE_ARCHIVE" \
        "$ANDROID_BUILDER_ARCHIVE" "$CARGO_VENDOR_CONFIG" "$VIRTIOFSD_PACKAGE"
    /usr/bin/sha256sum -- \
        "$ANDROID_EMULATOR_ARCHIVE" "$ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE" \
        "$ANDROID_EMULATOR_ADB" "$DEV_CHECK_IMAGE_ARCHIVE" \
        "$ANDROID_BUILDER_ARCHIVE" "$CARGO_VENDOR_CONFIG" "$VIRTIOFSD_PACKAGE"
    android_emulator_observer_dependency_inventory
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
        [ -f "$PA_RUNTIME_CANDIDATE" ] && [ ! -L "$PA_RUNTIME_CANDIDATE" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$PA_RUNTIME_CANDIDATE")" = \
                 "$HOST_UID:$HOST_GID:400:1:$PA_RUNTIME_CANDIDATE_ARCHIVE_SIZE" ] \
            || fail 'Android peer PulseAudio candidate metadata differs'
        verify_sha256 "$PA_RUNTIME_CANDIDATE" "$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256"
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$PA_RUNTIME_CANDIDATE"
        /usr/bin/sha256sum -- "$PA_RUNTIME_CANDIDATE"
    fi
}

android_emulator_observer_dependency_inventory() {
    local kind group artifact version filename size digest mode extra root path coordinate
    local records=0 jars=0 protoc=0
    local -a matches=()
    local -A coordinates=() paths=()
    while IFS=$'\t' read -r kind group artifact version filename size digest mode extra; do
        [ -n "$kind" ] && [ -z "$extra" ] \
            && [[ "$group" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]*$ ]] \
            && [[ "$artifact" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]*$ ]] \
            && [[ "$version" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]*$ ]] \
            && [[ "$filename" =~ ^[A-Za-z0-9][A-Za-z0-9_.-]*$ ]] \
            && [[ "$size" =~ ^[1-9][0-9]*$ ]] \
            && [[ "$digest" =~ ^[0-9a-f]{64}$ ]] \
            || return 1
        root="$ONLINE_INPUTS/gradle-home/caches/modules-2/files-2.1/$group/$artifact/$version"
        [ -d "$root" ] && [ ! -L "$root" ] || return 1
        mapfile -d '' -t matches < <(/usr/bin/find "$root" \
            -mindepth 1 -maxdepth 2 -type f -name "$filename" -print0)
        [ "${#matches[@]}" -eq 1 ] || return 1
        path=${matches[0]}
        coordinate="$kind:$group:$artifact:$version:$filename"
        [ -z "${coordinates[$coordinate]+present}" ] \
            && [ -z "${paths[$path]+present}" ] \
            || return 1
        coordinates[$coordinate]=1
        paths[$path]=1
        [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:$mode:1:$size" ] \
            && [ "$(/usr/bin/sha256sum "$path" | /usr/bin/cut -d ' ' -f 1)" = \
                 "$digest" ] \
            || return 1
        case "$kind" in
            protoc)
                [ "$artifact:$version:$filename:$mode" = \
                  'protoc:3.20.1:protoc-3.20.1-linux-x86_64.exe:500' ] \
                    || return 1
                protoc=$((protoc + 1))
                ;;
            jar)
                [ "$filename:$mode" = "$artifact-$version.jar:400" ] \
                    || return 1
                jars=$((jars + 1))
                ;;
            *) return 1 ;;
        esac
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$path"
        /usr/bin/sha256sum -- "$path"
        records=$((records + 1))
    done <"$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES"
    [ "$records:$jars:$protoc" = 32:31:1 ]
}

android_runtime_artifact_inventory() {
    local destination apk checksum test_apk test_checksum
    destination="$ANDROID_ARTIFACT_INPUT_ROOT/$ANDROID_ARTIFACT_DESTINATION"
    apk="$destination/rustdesk-x86_64-runtime-test.apk"
    checksum="$apk.sha256"
    test_apk="$destination/rustdesk-x86_64-instrumentation-test.apk"
    test_checksum="$test_apk.sha256"
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- \
        "$ANDROID_ARTIFACT_INPUT_ROOT" "$destination"
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$apk" "$checksum" "$test_apk" "$test_checksum"
    /usr/bin/sha256sum -- "$apk" "$checksum" "$test_apk" "$test_checksum"
    /usr/bin/find "$ANDROID_ARTIFACT_INPUT_ROOT" -xdev -mindepth 1 \
        -printf '%P:%y\n' | LC_ALL=C /usr/bin/sort
}

android_peer_runtime_inventory() {
    local name path size
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ANDROID_PEER_SHARE_ROOT" "$ANDROID_PEER_INPUT_ROOT"
    for name in rustdesk seed_password probe_client smoke_readiness \
        flutter-peer-source-x11 smoke-bind-loopback.so smoke-server-launcher peer-manifest.json; do
        path="$ANDROID_PEER_INPUT_ROOT/$name"
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$path")" = "$HOST_UID:$HOST_GID:400:1" ] \
            || return 1
        size=$(/usr/bin/stat -c '%s' -- "$path") || return 1
        [ "$size" -ge 1 ] && [ "$size" -le 536870912 ] || return 1
        [ "$name" != peer-manifest.json ] || [ "$size" -le 8192 ] || return 1
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$path"
        /usr/bin/sha256sum -- "$path"
    done
    /usr/bin/find "$ANDROID_PEER_INPUT_ROOT" -xdev -mindepth 1 -maxdepth 1 \
        -printf '%f:%y\n' | LC_ALL=C /usr/bin/sort
}

linux_flutter_engine_inventory() {
    local path
    [ -d "$FLUTTER_APP_ENGINE_ROOT" ] && [ ! -L "$FLUTTER_APP_ENGINE_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$FLUTTER_APP_ENGINE_ROOT")" = "$FLUTTER_APP_ENGINE_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$FLUTTER_APP_ENGINE_ROOT")" = "$FLUTTER_APP_ENGINE_ID:$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/find "$FLUTTER_APP_ENGINE_ROOT" -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C /usr/bin/sort)" = \
             $'flutter-linux-engine.tar\nflutter-linux-engine.tar.sha256' ] || return 1
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%y:%z' -- "$FLUTTER_APP_ENGINE_ROOT"
    for path in "$FLUTTER_APP_ENGINE_ROOT/flutter-linux-engine.tar" "$FLUTTER_APP_ENGINE_ROOT/flutter-linux-engine.tar.sha256"; do
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$path")" = "$HOST_UID:$HOST_GID:400:1" ] \
            && [ "$(/usr/bin/stat -c '%s' -- "$path")" -le 536870912 ] || return 1
        if [ "${path##*/}" = flutter-linux-engine.tar.sha256 ]; then
            [ "$(/usr/bin/stat -c '%s' -- "$path")" -le 256 ] || return 1
        fi
        /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$path" || return 1
        /usr/bin/sha256sum -- "$path" || return 1
    done
}

linux_flutter_app_inventory() {
    local path kind count=0 files=0 directories=0 bytes=0 size
    [ "$(/usr/bin/find "$FLUTTER_APP_INPUT_PARENT" -mindepth 1 -maxdepth 1 -printf '%f\n')" = linux-x86_64-flutter-app ] \
        || return 1
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%y:%z' -- "$FLUTTER_APP_INPUT_PARENT"
    while IFS= read -r -d '' path; do
        count=$((count + 1))
        [ "$count" -le 641 ] || return 1
        kind=$(/usr/bin/stat -c '%F' -- "$path") || return 1
        case "$kind" in
            directory)
                directories=$((directories + 1))
                [ "$directories" -le 128 ] \
                    && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$path")" = "$HOST_UID:$HOST_GID:500" ] || return 1
                ;;
            'regular file')
                files=$((files + 1))
                size=$(/usr/bin/stat -c '%s' -- "$path") || return 1
                bytes=$((bytes + size))
                [ "$files" -le 513 ] && [ "$size" -le 536870912 ] && [ "$bytes" -le 2148007936 ] \
                    && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$path")" = "$HOST_UID:$HOST_GID:400:1" ] || return 1
                /usr/bin/sha256sum -- "$path" || return 1
                ;;
            *) return 1 ;;
        esac
        /usr/bin/stat -c '%n:%d:%i:%u:%g:%a:%h:%s:%y:%z' -- "$path" || return 1
    done < <(/usr/bin/find "$FLUTTER_APP_INPUT_ROOT" -xdev -print0 | LC_ALL=C /usr/bin/sort -z)
    [ "$files" -ge 8 ] && [ "$directories" -ge 4 ]
}

android_rust_target_input_inventory() {
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS"
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$ANDROID_BUILDER_ARCHIVE" "$VIRTIOFSD_PACKAGE"
    /usr/bin/sha256sum -- "$ANDROID_BUILDER_ARCHIVE" "$VIRTIOFSD_PACKAGE"
}

linux_service_uid_input_inventory() {
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS"
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$DEV_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
    /usr/bin/sha256sum -- "$DEV_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
    if [ "$MODE" = linux-ipc-parent-tests ]; then
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$CARGO_VENDOR_ROOT/libc-0.2.171"
        /usr/bin/sha256sum -- "$CARGO_VENDOR_ROOT/libc-0.2.171/.cargo-checksum.json"
        /usr/bin/sha256sum -- "$CARGO_VENDOR_CONFIG"
    fi
}

require_exact_fixed_receipt() {
    local expected=$1 label=$2
    local -a receipts=()
    mapfile -t receipts < <(/usr/bin/grep -Fo -- "$expected" "$SERIAL_LOG" || true)
    [ "${#receipts[@]}" -eq 1 ] && [ "${receipts[0]}" = "$expected" ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail "$label is absent or duplicated"; }
}

require_android_renderer_receipt() {
    local -a receipts=()
    mapfile -t receipts < <(
        /usr/bin/grep -Eo \
            'ANDROID_EMULATOR_RENDERER=pass requested=swiftshader observed=swiftshader angle=(present|absent) gles_sha256=[0-9a-f]{64}' \
            "$SERIAL_LOG" || true
    )
    [ "${#receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android renderer receipt is absent or duplicated'; }
    [ "$(/usr/bin/grep -Fo 'ANDROID_EMULATOR_RENDERER=' "$SERIAL_LOG" | /usr/bin/wc -l)" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android renderer receipt is malformed or duplicated'; }
}

publish_android_runtime_artifact() {
    local pending_path pending_id destination artifact checksum test_apk test_checksum
    [ "$MODE" = android-emulator-app ] \
        && [ -n "$ANDROID_ARTIFACT_PENDING" ] \
        && [ -n "$ANDROID_ARTIFACT_SHA256" ] \
        && [ -n "$ARTIFACT_OUTPUT_PARENT" ] \
        || fail 'Android artifact publication authority is incomplete'
    [ -d "$ARTIFACT_OUTPUT_PARENT" ] && [ ! -L "$ARTIFACT_OUTPUT_PARENT" ] \
        && [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ARTIFACT_OUTPUT_PARENT")" = \
             "$ARTIFACT_OUTPUT_PARENT_ID:$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ARTIFACT_OUTPUT_FD")" = \
             "$ARTIFACT_OUTPUT_PARENT_ID" ] \
        || fail 'commit-bound Android artifact output authority changed'
    [ "$ANDROID_ARTIFACT_PENDING" != "$ANDROID_ARTIFACT_DESTINATION" ] \
        || fail 'Android artifact pending and destination names collide'
    pending_path="$ARTIFACT_OUTPUT_PARENT/$ANDROID_ARTIFACT_PENDING"
    [ -d "$pending_path" ] && [ ! -L "$pending_path" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$pending_path")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'prepared Android artifact output metadata differs'
    pending_id="$(/usr/bin/stat -c '%d:%i' -- "$pending_path")"
    /usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C \
        /usr/bin/python3 -I -S "$ARTIFACT_RESULT_PUBLISHER_SOURCE" \
            --commit \
            --artifact-kind android-x86_64-test \
            --output-parent "$ARTIFACT_OUTPUT_PARENT" \
            --output-parent-identity "$ARTIFACT_OUTPUT_PARENT_ID" \
            --pending "$ANDROID_ARTIFACT_PENDING" \
            --pending-identity "$pending_id" \
            --destination "$ANDROID_ARTIFACT_DESTINATION" \
        || fail 'prepared Android artifact could not be committed'
    destination="$ARTIFACT_OUTPUT_PARENT/$ANDROID_ARTIFACT_DESTINATION"
    artifact="$destination/rustdesk-x86_64-runtime-test.apk"
    checksum="$artifact.sha256"
    test_apk="$destination/rustdesk-x86_64-instrumentation-test.apk"
    test_checksum="$test_apk.sha256"
    [ -d "$destination" ] && [ ! -L "$destination" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$destination")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/find "$ARTIFACT_OUTPUT_PARENT" -mindepth 1 -maxdepth 1 -printf '%f\n')" = \
             "$ANDROID_ARTIFACT_DESTINATION" ] \
        && [ "$(/usr/bin/find "$destination" -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C /usr/bin/sort)" = \
             $'rustdesk-x86_64-instrumentation-test.apk\nrustdesk-x86_64-instrumentation-test.apk.sha256\nrustdesk-x86_64-runtime-test.apk\nrustdesk-x86_64-runtime-test.apk.sha256' ] \
        || fail 'published Android artifact inventory differs'
    for file in "$artifact" "$checksum" "$test_apk" "$test_checksum"; do
        [ -f "$file" ] && [ ! -L "$file" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$file")" = \
                 "$HOST_UID:$HOST_GID:400:1" ] \
            || fail 'published Android artifact file metadata differs'
    done
    [ "$(<"$checksum")" = \
      "$ANDROID_ARTIFACT_SHA256  rustdesk-x86_64-runtime-test.apk" ] \
        && [ "$(/usr/bin/sha256sum "$artifact" | /usr/bin/awk '{ print $1 }')" = \
             "$ANDROID_ARTIFACT_SHA256" ] \
        && [ "$(<"$test_checksum")" = \
             "$ANDROID_TEST_APK_SHA256  rustdesk-x86_64-instrumentation-test.apk" ] \
        && [ "$(/usr/bin/sha256sum "$test_apk" | /usr/bin/awk '{ print $1 }')" = \
             "$ANDROID_TEST_APK_SHA256" ] \
        || fail 'published Android artifact digest differs'
    ARTIFACT_PUBLISHED=1
}

publish_android_peer_artifact() {
    local pending_path pending_id destination
    [ "$MODE" = android-peer-build ] \
        && [[ "$ANDROID_ARTIFACT_PENDING" =~ ^\.android-peer-pending-[0-9a-f]{64}$ ]] \
        && [[ "$ANDROID_ARTIFACT_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        && [ -n "$ARTIFACT_OUTPUT_PARENT" ] \
        || fail 'Android peer publication authority is incomplete'
    [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ARTIFACT_OUTPUT_PARENT")" = \
      "$ARTIFACT_OUTPUT_PARENT_ID:$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ARTIFACT_OUTPUT_FD")" = \
             "$ARTIFACT_OUTPUT_PARENT_ID" ] \
        || fail 'Android peer output authority changed'
    pending_path="$ARTIFACT_OUTPUT_PARENT/$ANDROID_ARTIFACT_PENDING"
    [ -d "$pending_path" ] && [ ! -L "$pending_path" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$pending_path")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'Android peer pending root metadata differs'
    pending_id="$(/usr/bin/stat -c '%d:%i' -- "$pending_path")"
    destination="$(/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C \
        /usr/bin/python3 -I -S "$ANDROID_PEER_ARTIFACT_SOURCE" commit \
            --parent "$ARTIFACT_OUTPUT_PARENT" --parent-identity "$ARTIFACT_OUTPUT_PARENT_ID" \
            --pending "$ANDROID_ARTIFACT_PENDING" --pending-identity "$pending_id" \
            --manifest-sha256 "$ANDROID_ARTIFACT_SHA256" \
            --source-commit "$ANDROID_EMULATOR_SOURCE_COMMIT" \
            --source-tree "$ANDROID_EMULATOR_SOURCE_TREE" \
            --builder-config "$DEV_CHECK_IMAGE_CONFIG_ID" \
            --vendor-closure "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            --vendor-config "$SHA256_CARGO_VENDOR_CONFIG" \
            --rust-toolchain "${RUST_VERSION}.0-x86_64-unknown-linux-gnu")" \
        || fail 'Android peer capsule could not be committed'
    [ "$destination" = "$ARTIFACT_OUTPUT_PARENT/linux-x86_64-peer" ] \
        || fail 'Android peer publication returned a different destination'
    ARTIFACT_PUBLISHED=1
}

publish_linux_flutter_app_artifact() {
    local pending_path pending_id destination
    [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ] \
        && [[ "$FLUTTER_APP_PENDING" =~ ^\.linux-flutter-pending-[0-9a-f]{64}$ ]] \
        && [[ "$FLUTTER_APP_MANIFEST_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        && [ -n "$FLUTTER_APP_BUILD_CONTEXT" ] \
        || fail 'Linux Flutter app publication authority is incomplete'
    [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ARTIFACT_OUTPUT_PARENT")" = \
      "$ARTIFACT_OUTPUT_PARENT_ID:$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ARTIFACT_OUTPUT_FD")" = \
             "$ARTIFACT_OUTPUT_PARENT_ID" ] \
        || fail 'Linux Flutter app output authority changed'
    pending_path="$ARTIFACT_OUTPUT_PARENT/$FLUTTER_APP_PENDING"
    [ -d "$pending_path" ] && [ ! -L "$pending_path" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$pending_path")" = "$HOST_UID:$HOST_GID:700" ] \
        || fail 'Linux Flutter app pending authority differs'
    pending_id="$(/usr/bin/stat -c '%d:%i' -- "$pending_path")"
    destination="$(/usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C \
        /usr/bin/python3 -I -S "$LINUX_FLUTTER_ARTIFACT_SOURCE" commit \
            --parent "$ARTIFACT_OUTPUT_PARENT" --parent-identity "$ARTIFACT_OUTPUT_PARENT_ID" \
            --pending "$FLUTTER_APP_PENDING" --pending-identity "$pending_id" \
            --context "$FLUTTER_APP_BUILD_CONTEXT" --manifest-sha256 "$FLUTTER_APP_MANIFEST_SHA256")" \
        || fail 'Linux Flutter app capsule could not be committed'
    [ "$destination" = "$ARTIFACT_OUTPUT_PARENT/linux-x86_64-flutter-app" ] \
        || fail 'Linux Flutter app publication returned a different destination'
    ARTIFACT_PUBLISHED=1
}

android_peer_input_inventory() {
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS" "$CARGO_VENDOR_ROOT"
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$DEV_CHECK_IMAGE_ARCHIVE" "$CARGO_VENDOR_CONFIG" "$VIRTIOFSD_PACKAGE"
    /usr/bin/sha256sum -- "$DEV_CHECK_IMAGE_ARCHIVE" "$CARGO_VENDOR_CONFIG" "$VIRTIOFSD_PACKAGE"
}

cm_pa_input_inventory() {
    local name size digest url extra count=0 file
    android_peer_input_inventory
    if [ "$CM_DIRECTORY_DOWNLOAD" -eq 1 ]; then
        return 0
    fi
    [ -d "$ONLINE_INPUTS/xvfb-debs" ] && [ ! -L "$ONLINE_INPUTS/xvfb-debs" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS/xvfb-debs")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'CM PulseAudio Xvfb input directory differs'
    [ -f "$PA_RUNTIME_CANDIDATE" ] && [ ! -L "$PA_RUNTIME_CANDIDATE" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$PA_RUNTIME_CANDIDATE")" = \
             "$HOST_UID:$HOST_GID:400:1:$PA_RUNTIME_CANDIDATE_ARCHIVE_SIZE" ] \
        || fail 'CM PulseAudio candidate metadata differs'
    verify_sha256 "$PA_RUNTIME_CANDIDATE" "$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256"
    /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$PA_RUNTIME_CANDIDATE"
    /usr/bin/sha256sum -- "$PA_RUNTIME_CANDIDATE"
    /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS/xvfb-debs"
    while IFS=$'\t' read -r name size digest url extra; do
        [ -n "$name" ] || continue
        [[ "$name" == \#* ]] && continue
        [ -z "$extra" ] && [[ "$name" =~ ^[a-z0-9][a-z0-9-]*$ ]] \
            || fail 'CM PulseAudio Xvfb package record differs'
        file="$ONLINE_INPUTS/xvfb-debs/$name.deb"
        [ -f "$file" ] && [ ! -L "$file" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$file")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "CM PulseAudio Xvfb package metadata differs: $name"
        verify_sha256 "$file" "$digest"
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$file"
        /usr/bin/sha256sum -- "$file"
        count=$((count + 1))
    done <"$SCRIPT_DIR/smoke-xvfb-packages.tsv"
    [ "$count" -eq 7 ] \
        && [ "$(/usr/bin/find "$ONLINE_INPUTS/xvfb-debs" -mindepth 1 -maxdepth 1 -printf x)" = xxxxxxx ] \
        || fail 'CM PulseAudio Xvfb package closure differs'
}

reconcile_socket() {
    local path=$1
    if [ -e "$path" ] || [ -L "$path" ]; then
        verify_private_socket "$path" || return 1
        /usr/bin/rm -- "$path" || return 1
    fi
}

verify_private_socket() {
    local path=$1 mode
    [ -S "$path" ] && [ ! -L "$path" ] || return 1
    [ "$(/usr/bin/stat -c '%u:%g' -- "$path")" = "$HOST_UID:$HOST_GID" ] \
        || return 1
    mode="$(/usr/bin/stat -c '%a' -- "$path")" || return 1
    [ $((8#$mode & 077)) -eq 0 ] || return 1
}

cleanup() {
    local status=$? cleanup_failed=0 retired=0 index pid start socket
    # A second signal must not stop the cleanup halfway.
    trap - EXIT
    trap '' HUP INT TERM
    if [ -n "$VM_OWNER_PID" ]; then
        # Its generation is exact even before it has become `timeout`.
        if is_live_process_generation "$VM_OWNER_PID" "$VM_OWNER_START"; then
            kill -TERM "$VM_OWNER_PID" 2>/dev/null || cleanup_failed=1
        fi
        wait "$VM_OWNER_PID" 2>/dev/null || true
        VM_OWNER_PID=
        VM_OWNER_START=
    fi
    terminate_exact_vm_process || cleanup_failed=1
    VM_PID=
    VM_START=
    for index in "${!VIRTIOFSD_PIDS[@]}"; do
        pid=${VIRTIOFSD_PIDS[index]}
        start=${VIRTIOFSD_STARTS[index]}
        if terminate_owned_virtiofsd_generation "$pid" "$start"; then
            wait "$pid" 2>/dev/null || true
        else
            cleanup_failed=1
        fi
    done
    VIRTIOFSD_PIDS=()
    VIRTIOFSD_STARTS=()
    if [ -n "$CAPTURE_PID" ]; then
        if is_exact_capture_process; then
            kill -TERM "$CAPTURE_PID" 2>/dev/null || cleanup_failed=1
        fi
        wait "$CAPTURE_PID" 2>/dev/null || true
        CAPTURE_PID=
        CAPTURE_START=
    fi
    if [ -n "$OUTPUT_CAPTURE_PID" ]; then
        if is_exact_capture_process "$OUTPUT_CAPTURE_PID" "$OUTPUT_CAPTURE_START"; then
            kill -TERM "$OUTPUT_CAPTURE_PID" 2>/dev/null || cleanup_failed=1
        fi
        wait "$OUTPUT_CAPTURE_PID" 2>/dev/null || true
        OUTPUT_CAPTURE_PID=
        OUTPUT_CAPTURE_START=
    fi
    if [ -n "$KERNEL_FD" ]; then
        exec {KERNEL_FD}<&- || cleanup_failed=1
        KERNEL_FD=
    fi
    if [ -n "$INITRD_FD" ]; then
        exec {INITRD_FD}<&- || cleanup_failed=1
        INITRD_FD=
    fi
    if [ -n "$ANDROID_ARTIFACT_INPUT_FD" ]; then
        exec {ANDROID_ARTIFACT_INPUT_FD}<&- || cleanup_failed=1
        ANDROID_ARTIFACT_INPUT_FD=
    fi
    if [ -n "$ANDROID_PEER_INPUT_FD" ]; then
        exec {ANDROID_PEER_INPUT_FD}<&- || cleanup_failed=1
        ANDROID_PEER_INPUT_FD=
    fi
    if [ -n "$FLUTTER_APP_INPUT_FD" ]; then
        exec {FLUTTER_APP_INPUT_FD}<&- || cleanup_failed=1
        FLUTTER_APP_INPUT_FD=
    fi
    if [ -n "$FLUTTER_APP_ENGINE_FD" ]; then
        exec {FLUTTER_APP_ENGINE_FD}<&- || cleanup_failed=1
        FLUTTER_APP_ENGINE_FD=
    fi
    if [ -n "$ARTIFACT_OUTPUT_FD" ]; then
        exec {ARTIFACT_OUTPUT_FD}<&- || cleanup_failed=1
        ARTIFACT_OUTPUT_FD=
    fi
    retire_vm_storage "$cleanup_failed" || retired=$?
    case "$retired" in
        0) ;;
        2) [ "$status" -ne 0 ] || status=1 ;;
        75) status=75 ;;
        *) cleanup_failed=1 ;;
    esac
    if [ "$ARTIFACT_PUBLISHED" -eq 0 ] && [ -n "$ARTIFACT_OUTPUT_PARENT" ]; then
        if [ -d "$ARTIFACT_OUTPUT_PARENT" ] && [ ! -L "$ARTIFACT_OUTPUT_PARENT" ] \
           && [ "$(/usr/bin/stat -c '%d:%i' -- "$ARTIFACT_OUTPUT_PARENT" 2>/dev/null)" = \
                "$ARTIFACT_OUTPUT_PARENT_ID" ]; then
            if { [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ] || [ "$MODE" = linux-flutter-engine-build ]; } \
               && [ -n "$(/usr/bin/find "$ARTIFACT_OUTPUT_PARENT" -mindepth 1 -maxdepth 1 -print -quit)" ]; then
                printf 'verifier-VM authority smoke: retaining uncommitted artifact evidence at %s\n' \
                    "$ARTIFACT_OUTPUT_PARENT" >&2
            else
            /usr/bin/python3 -I -S "$CLEANUP_HELPER" \
                --remove-private-root "$ARTIFACT_OUTPUT_PARENT" \
                --expected-identity "$ARTIFACT_OUTPUT_PARENT_ID" \
                || cleanup_failed=1
            fi
        else
            cleanup_failed=1
        fi
    fi
    if [ -n "$RUN" ] && [ -d "$RUN" ] && [ ! -L "$RUN" ] \
       && [ "$(/usr/bin/stat -c '%d:%i' -- "$RUN" 2>/dev/null)" = "$RUN_ID" ]; then
        if [ "$LISTENER_BASELINE_RECORDED" -eq 1 ] && [ "$LISTENER_AFTER_RECORDED" -eq 0 ]; then
            if ! capture_final_listeners; then
                printf 'verifier-VM authority smoke: final listener observation failed; retaining diagnostics\n' >&2
                cleanup_failed=1
            fi
        fi
        reconcile_socket "$RUN/serial.sock" || cleanup_failed=1
        reconcile_socket "$RUN/output.sock" || cleanup_failed=1
        reconcile_socket "$RUN/qmp.sock" || cleanup_failed=1
        for socket in "${VIRTIOFS_SOCKETS[@]}"; do
            reconcile_socket "$socket" || cleanup_failed=1
        done
        if [ "$RUN_COMPLETE" -eq 1 ] && [ "$status" -eq 0 ] && [ "$cleanup_failed" -eq 0 ]; then
            /usr/bin/python3 -I -S "$SCRIPT_DIR/verify-private-tree-closure.py" \
                --remove-private-root "$RUN" --expected-identity "$RUN_ID" \
                || cleanup_failed=1
        elif [ "$cleanup_failed" -eq 0 ]; then
            vm_keep_failed_run || cleanup_failed=1
        fi
        [ "$cleanup_failed" -eq 0 ] \
            || printf 'verifier-VM authority smoke: cleanup is uncertain; %s and its marker %s block new runs until they are reconciled (scripts/README.md, "Interrupted runs")\n' \
                "$RUN" "$RUN_MARKER" >&2
    elif [ -n "$RUN" ]; then
        cleanup_failed=1
    fi
    if [ -n "$RUN_MARKER" ] && [ "$cleanup_failed" -eq 0 ]; then
        /usr/bin/python3 -I -S "$CLEANUP_HELPER" \
            --remove-empty-private-root "$RUN_MARKER" \
            --expected-identity "$RUN_MARKER_ID" \
            || cleanup_failed=1
    fi
    if [ -n "$RUN_ADMISSION_FD" ]; then
        exec {RUN_ADMISSION_FD}<&- || cleanup_failed=1
        RUN_ADMISSION_FD=
    fi
    [ "$cleanup_failed" -eq 0 ] || [ "$status" -ne 0 ] || status=1
    exit "$status"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

[ "$(/usr/bin/uname -s):$(/usr/bin/uname -m)" = Linux:x86_64 ] \
    || fail 'verifier VM requires a Linux x86_64 orchestration host'
for tool in /usr/bin/awk /usr/bin/chmod /usr/bin/cmp /usr/bin/comm /usr/bin/cp /usr/bin/env \
    /usr/bin/find /usr/bin/findmnt /usr/bin/flock /usr/bin/install \
    /usr/bin/dpkg-deb /usr/bin/git /usr/bin/grep /usr/bin/id /usr/bin/mkdir /usr/bin/mktemp /usr/bin/python3 \
    /usr/bin/qemu-img /usr/bin/qemu-system-x86_64 /usr/bin/readlink /usr/bin/rm \
    /usr/bin/seq /usr/bin/sha256sum /usr/bin/sha512sum /usr/bin/sleep /usr/bin/sort \
    /usr/bin/ss /usr/bin/stat /usr/bin/tail /usr/bin/timeout /usr/bin/uname /usr/bin/wc \
    /usr/bin/xorriso /usr/bin/jq /usr/bin/tar /usr/bin/head /usr/bin/mv; do
    resolved="$(/usr/bin/readlink -f -- "$tool" 2>/dev/null)" \
        || fail "cannot resolve fixed host orchestration tool: $tool"
    [ -f "$resolved" ] && [ ! -L "$resolved" ] && [ -x "$resolved" ] \
        || fail "fixed host orchestration tool is unavailable: $tool"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$resolved")" = 0:0:755:1 ] \
        || fail "fixed host orchestration tool metadata changed: $tool"
done
[ -c /dev/kvm ] && [ -r /dev/kvm ] && [ -w /dev/kvm ] \
    || fail '/dev/kvm is unavailable to the invoking non-root user'
[ -d "$INPUT_ROOT" ] && [ ! -L "$INPUT_ROOT" ] \
    || fail 'verifier-VM inputs are absent; run scripts/online-fetch.sh --verifier-vm-inputs'
for private_root in "$INPUT_ROOT" "$RUN_ROOT"; do
    [ -d "$private_root" ] && [ ! -L "$private_root" ] \
        || fail "verifier-VM private root is absent or ambiguous: $private_root"
    [ "$(/usr/bin/readlink -f -- "$private_root" 2>/dev/null)" = "$private_root" ] \
        || fail "verifier-VM private root is not absolute and canonical: $private_root"
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$private_root")" = \
      "$HOST_UID:$HOST_GID:700" ] \
        || fail "verifier-VM private root is not current-user/current-group mode 0700: $private_root"
done
# Every workload runs on one exact clean commit, and its results name that commit. The main
# checkout runs only pushed master. A lane's linked worktree runs its own detached commit,
# which may not have landed yet; the receipt says so. The Debian lifecycle instead binds the
# release parent's detached snapshot to the commit of the release artifact.
FOCUSED_TEST_COMMIT=
FOCUSED_TEST_TREE=
admit_source() {
    local earlier=$FOCUSED_TEST_COMMIT source
    FOCUSED_TEST_COMMIT="$(git_closed -C "$REPO_ROOT" rev-parse --verify 'HEAD^{commit}')" \
        || fail 'cannot resolve the source commit'
    FOCUSED_TEST_TREE="$(git_closed -C "$REPO_ROOT" rev-parse --verify 'HEAD^{tree}')" \
        || fail 'cannot resolve the source tree'
    [ "${earlier:-$FOCUSED_TEST_COMMIT}" = "$FOCUSED_TEST_COMMIT" ] \
        || fail 'the source commit changed while the run waited for its slot'
    pushed_commit="$(git_closed -C "$REPO_ROOT" rev-parse --verify 'refs/remotes/origin/master^{commit}')" \
        || fail 'cannot resolve pushed master'
    head_status=0
    head_branch="$(git_closed -C "$REPO_ROOT" symbolic-ref --quiet HEAD)" || head_status=$?
    if [ "$REPO_ROOT" = "$MAIN_CHECKOUT" ]; then
        [ "$head_branch" = refs/heads/master ] && [ "$FOCUSED_TEST_COMMIT" = "$pushed_commit" ] \
            || fail 'the main checkout runs only pushed master; run other commits from a detached lane worktree'
    else
        [ "$head_status" -eq 1 ] || fail 'a lane worktree must have a detached HEAD'
    fi
    source_changes="$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" \
        || fail 'cannot inspect the source tree'
    [ -z "$source_changes" ] || fail 'the source tree must be clean; commit the exact source first'
    # `git status` trusts the assume-unchanged and skip-worktree flags, so refuse both.
    unwatched_sources="$(git_closed -C "$REPO_ROOT" ls-files -v | /usr/bin/awk '!/^H / { print }')" \
        || fail 'cannot inspect the source index flags'
    [ -z "$unwatched_sources" ] || fail 'the index hides source changes from git status'
    replacement_refs="$(git_closed -C "$REPO_ROOT" for-each-ref --format='%(refname)' refs/replace)" \
        || fail 'cannot inspect Git replacement refs'
    [ -z "$replacement_refs" ] || fail 'Git replacement refs are forbidden'
    # These run on the host before the full harness source check.
    for source in "$VM_STORAGE_SOURCE" "$SCRIPT_DIR/vm-transient-storage.sh" "$CLEANUP_HELPER"; do
        verify_committed_test_source "$source"
    done
}
# Only the main checkout publishes the shared boot cache, and it runs alone while it does.
if [ "$REPO_ROOT" = "$MAIN_CHECKOUT" ] && [ "$BASE_READONLY_TEST" -eq 0 ] \
   && [ ! -d "$INPUT_ROOT/direct-boot-${VERIFIER_VM_KERNEL_RELEASE}" ]; then
    VM_WRITES_INPUTS=1
fi
if [ "$MODE" = debian-systemd-lifecycle ]; then
    vm_storage_preflight
else
    # Refuse a wrong source before the wait for the slot, and one that changed during it.
    # Every later check of sources and inputs then runs after the wait.
    admit_source
    vm_storage_preflight
    admit_source
    source_landed=no
    ! git_closed -C "$REPO_ROOT" merge-base --is-ancestor "$FOCUSED_TEST_COMMIT" "$pushed_commit" \
        || source_landed=yes
    printf 'VERIFIER_VM_SOURCE=admitted commit=%s tree=%s clean=yes landed=%s\n' \
        "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$source_landed"
fi
ANDROID_EMULATOR_SOURCE_COMMIT=$FOCUSED_TEST_COMMIT
ANDROID_EMULATOR_SOURCE_TREE=$FOCUSED_TEST_TREE
ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256=
frame_inputs_before=
debian_polkit_sources_before=
if [ "$MODE" = network-impairment-probe ]; then
    verify_committed_test_source "$SCRIPT_DIR/test-network-impairment-native.py"
    verify_committed_test_source "$SCRIPT_DIR/flutter-peer-netem.py"
fi
debian_package_inputs_before=
debian_maintainer_sources=()
debian_maintainer_sources_before=
if [ "$MODE" = debian-maintainer-tests ]; then
    debian_maintainer_sources=("$SCRIPT_DIR/test-debian-maintainer-native.py"
        "$REPO_ROOT/res/DEBIAN/preinst" "$REPO_ROOT/res/DEBIAN/postinst"
        "$REPO_ROOT/res/DEBIAN/prerm" "$REPO_ROOT/res/DEBIAN/postrm"
        "$REPO_ROOT/res/rustdesk.init" "$REPO_ROOT/res/rustdesk.service")
    for source in "${debian_maintainer_sources[@]}"; do
        [ -f "$source" ] && [ ! -L "$source" ] || fail 'Debian maintainer source is absent or ambiguous'
        verify_committed_test_source "$source"
    done
    debian_maintainer_sources_before="$(/usr/bin/sha256sum "${debian_maintainer_sources[@]}")"
fi
ledger_token_inputs_before=
if [ "$MODE" = media-kernel-tests ] || [ "$FLUTTER_CAMERA_NATIVE" -eq 1 ]; then
    media_sources=("$MEDIA_BOOT_SOURCE" "$MEDIA_GUEST_SOURCE" "$PIN_SOURCE" "$VM_STORAGE_SOURCE" "$SCRIPT_DIR/vm-transient-storage.sh")
    media_product_sources=()
    if [ "$MEDIA_NOKHWA" -eq 1 ]; then
        media_product_sources=(
            libs/protobuf_it/Cargo.toml libs/protobuf_it/build.rs libs/protobuf_it/src/lib.rs
            libs/hbb_common/build.rs libs/hbb_common/src/protos/mod.rs
            libs/hbb_common/protos/message.proto libs/hbb_common/protos/rendezvous.proto
            libs/scrap/src/common/camera.rs libs/scrap/src/common/mod.rs
            libs/scrap/src/common/x11.rs libs/scrap/src/common/frame_compare.rs
        )
        for source in "${media_product_sources[@]}"; do media_sources+=("$REPO_ROOT/$source"); done
        media_sources+=("$SCRIPT_DIR/verifier-media-nokhwa.py"
            "$SCRIPT_DIR/camera-native-probe/Cargo.toml" "$SCRIPT_DIR/camera-native-probe/Cargo.lock"
            "$SCRIPT_DIR/camera-native-probe/build.rs" "$SCRIPT_DIR/camera-native-probe/src/main.rs"
            "$REPO_ROOT/Cargo.toml" "$REPO_ROOT/Cargo.lock"
            "$REPO_ROOT/libs/nokhwa-bindings-linux/Cargo.toml" "$REPO_ROOT/libs/nokhwa-bindings-linux/src/lib.rs"
            "$REPO_ROOT/libs/nokhwa-bindings-linux/src/capture.rs"
            "$REPO_ROOT/libs/nokhwa-bindings-linux/README.md" "$REPO_ROOT/libs/nokhwa-bindings-linux/LICENSE"
            "$SCRIPT_DIR/online-input-provenance.py")
    fi
    for source in "${media_sources[@]}"; do
        [ -f "$source" ] && [ ! -L "$source" ] || fail 'media source is absent or ambiguous'
        verify_committed_test_source "$source"
    done
    [ -f "$MEDIA_KERNEL_PACKAGE" ] && [ ! -L "$MEDIA_KERNEL_PACKAGE" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' "$MEDIA_KERNEL_PACKAGE")" = \
             "$HOST_UID:$HOST_GID:400:1:$SIZE_VERIFIER_MEDIA_KERNEL_PACKAGE" ] \
        || fail 'media kernel package authority differs'
    verify_sha256 "$MEDIA_KERNEL_PACKAGE" "$SHA256_VERIFIER_MEDIA_KERNEL_PACKAGE"
    media_sources+=("$MEDIA_KERNEL_PACKAGE")
    if [ "$MEDIA_NOKHWA" -eq 1 ]; then
        [ -d "$CARGO_VENDOR_ROOT" ] && [ ! -L "$CARGO_VENDOR_ROOT" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' "$CARGO_VENDOR_ROOT")" = "$HOST_UID:$HOST_GID:500" ] \
            || fail 'camera vendor directory authority differs'
        for input in "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
                     "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG"; do
            path=${input%%:*}; remainder=${input#*:}; size=${remainder%%:*}; digest=${remainder#*:}
            [ -f "$path" ] && [ ! -L "$path" ] \
                && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' "$path")" = "$HOST_UID:$HOST_GID:400:1:$size" ] \
                || fail 'camera compiler input authority differs'
            verify_sha256 "$path" "$digest"
            media_sources+=("$path")
        done
    fi
    media_inputs_before="$(/usr/bin/sha256sum "${media_sources[@]}")"
fi
for source in "$VM_HOST_NETWORK_SOURCE" "$VM_HOST_NETWORK_TEST" "$VM_RUN_SOCKETS_SOURCE"; do
    [ -f "$source" ] && [ ! -L "$source" ] || fail 'host network source is absent or ambiguous'
    verify_committed_test_source "$source"
done
host_network_sources_before="$(/usr/bin/sha256sum "$VM_HOST_NETWORK_SOURCE" "$VM_HOST_NETWORK_TEST" "$VM_RUN_SOCKETS_SOURCE")"
if [ "$MODE" = dependency-inventory ]; then
    inventory_sources=(
        scripts/dependency-inventory.py Cargo.lock flutter/pubspec.yaml flutter/pubspec.lock
        .github/workflows/DISABLED.md build.rs libs/clipboard/build.rs libs/enigo/build.rs
        libs/hbb_common/build.rs libs/libsodium-sys/build.rs libs/portable/build.rs libs/protobuf/build.rs
        libs/protobuf_it/build.rs libs/scrap/build.rs
        scripts/camera-native-probe/build.rs
    )
    for source in "${inventory_sources[@]}"; do
        verify_committed_test_source "$REPO_ROOT/$source"
    done
    inventory_index="$(git_closed -C "$REPO_ROOT" rev-parse --path-format=absolute --git-path index)" \
        || fail 'cannot locate the dependency inventory index'
    [ -f "$inventory_index" ] && [ ! -L "$inventory_index" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%h' "$inventory_index")" = "$HOST_UID:$HOST_GID:1" ] \
        && [ "$(/usr/bin/stat -c '%s' "$inventory_index")" -le 16777216 ] \
        || fail 'dependency inventory index authority or bound differs'
    inventory_index_sha=$(/usr/bin/sha256sum "$inventory_index" | /usr/bin/awk '{print $1}')
    inventory_helper_sha=$(/usr/bin/sha256sum "$SCRIPT_DIR/dependency-inventory.py" | /usr/bin/awk '{print $1}')
    inventory_sources_before=$(
        cd "$REPO_ROOT"
        /usr/bin/sha256sum "$inventory_index" "${inventory_sources[@]}"
        /usr/bin/find .github/workflows -printf '%P:%y:%D:%i:%U:%G:%m:%s:%T@:%C@\n' | LC_ALL=C /usr/bin/sort
    )
fi
if [ "$MODE" = ledger-token-count ]; then
    ledger_count_sources=("$LEDGER_TOKEN_COUNT_SOURCE" "$HARDENING_SOURCE" "$PIN_SOURCE" "$VM_STORAGE_SOURCE" "$STORAGE_WATCH_TEST")
    requirements_input_sha=
    requirements_input_bytes=0
    if [ "$COUNT_REQUIREMENTS" -eq 1 ]; then
        ledger_count_sources+=("$REQUIREMENTS_SOURCE")
        requirements_input_sha=$(/usr/bin/sha256sum "$REQUIREMENTS_SOURCE" | /usr/bin/awk '{print $1}')
        requirements_input_bytes=$(/usr/bin/stat -c '%s' "$REQUIREMENTS_SOURCE")
    fi
    for source in "${ledger_count_sources[@]}"; do
        [ -f "$source" ] && [ ! -L "$source" ] || fail 'ledger token-count source is absent or ambiguous'
        verify_committed_test_source "$source"
    done
    [ -f "$LEDGER_TOKENIZER_ARCHIVE" ] && [ ! -L "$LEDGER_TOKENIZER_ARCHIVE" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' "$LEDGER_TOKENIZER_ARCHIVE")" = \
            "$HOST_UID:$HOST_GID:400:1:$LEDGER_TOKENIZER_ARCHIVE_SIZE" ] \
        || fail 'ledger tokenizer candidate authority differs'
    verify_sha256 "$LEDGER_TOKENIZER_ARCHIVE" "$SHA256_LEDGER_TOKENIZER_ARCHIVE"
    ledger_count_sources+=("$LEDGER_TOKENIZER_ARCHIVE")
    ledger_token_inputs_before="$(/usr/bin/sha256sum "${ledger_count_sources[@]}")"
    ledger_input_sha=$(/usr/bin/sha256sum "$HARDENING_SOURCE" | /usr/bin/awk '{print $1}')
    ledger_recipe_sha=$(/usr/bin/sha256sum "$LEDGER_TOKEN_COUNT_SOURCE" | /usr/bin/awk '{print $1}')
fi
if { [ "$MODE" = debian-polkit-tests ] || [ "$MODE" = debian-elf-role-tests ] || [ "$MODE" = debian-package-tests ]; }; then
    for source in "$DEBIAN_CONTROL_SOURCE" "$DEBIAN_PACKAGE_AUTHORITY_SOURCE"; do
        [ -f "$source" ] && [ ! -L "$source" ] || fail 'Debian polkit-test source is absent or ambiguous'
        verify_committed_test_source "$source"
    done
    debian_polkit_sources_before="$(/usr/bin/sha256sum "$DEBIAN_CONTROL_SOURCE" "$DEBIAN_PACKAGE_AUTHORITY_SOURCE")"
fi
if [ "$MODE" = linux-launcher-tests ]; then
    launcher_sources=("$REPO_ROOT/flutter/linux/main.cc" "$REPO_ROOT/flutter/linux/my_application.h"
        "$SCRIPT_DIR/test-linux-launcher-native.py")
    for source in "${launcher_sources[@]}"; do verify_committed_test_source "$source"; done
    launcher_sources_before="$(/usr/bin/sha256sum "${launcher_sources[@]}")"
fi
if [ "$MODE" = libyuv-port-tests ]; then
    libyuv_sources=("$SCRIPT_DIR/test-libyuv-port.py" "$SCRIPT_DIR/test-libyuv-port.cc"
        "$REPO_ROOT/libs/scrap/build.rs" "$REPO_ROOT/res/vcpkg/libyuv/"*)
    for source in "${libyuv_sources[@]}"; do verify_committed_test_source "$source"; done
    libyuv_archive="$ONLINE_INPUTS/libyuv-$LIBYUV_COMMIT.tar.gz"
    for input in "$libyuv_archive" "$DEB_BUILDER_ARCHIVE"; do
        [ -f "$input" ] && [ ! -L "$input" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' "$input")" = "$HOST_UID:$HOST_GID:400:1" ] \
            || fail 'libyuv port input authority differs'
    done
    verify_sha512 "$libyuv_archive" "$SHA512_LIBYUV"
    [ "$(/usr/bin/stat -c '%s' "$DEB_BUILDER_ARCHIVE")" = "$DEB_BUILDER_IMAGE_ARCHIVE_SIZE" ] \
        || fail 'libyuv port builder image size differs'
    verify_sha256 "$DEB_BUILDER_ARCHIVE" "$SHA256_DEB_BUILDER_IMAGE_ARCHIVE"
    libyuv_inputs_before="$(/usr/bin/sha256sum "${libyuv_sources[@]}" "$libyuv_archive" "$DEB_BUILDER_ARCHIVE")"
fi
if [ "$MODE" = debian-package-tests ] || [ "$MODE" = linux-launcher-tests ]; then
    [ "$MODE" != debian-package-tests ] || verify_committed_test_source "$REPO_ROOT/res/com.carriez.RustDesk.policy"
    [ -f "$DEV_CHECK_IMAGE_ARCHIVE" ] && [ ! -L "$DEV_CHECK_IMAGE_ARCHIVE" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' "$DEV_CHECK_IMAGE_ARCHIVE")" = \
            "$HOST_UID:$HOST_GID:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'Debian package-test compiler image authority differs'
    verify_sha256 "$DEV_CHECK_IMAGE_ARCHIVE" "$SHA256_DEV_CHECK_IMAGE_ARCHIVE"
    debian_package_inputs_before="$(/usr/bin/sha256sum "$DEV_CHECK_IMAGE_ARCHIVE" "$REPO_ROOT/res/com.carriez.RustDesk.policy")"
fi
if [ "$MODE" = pe-canonicalizer-tests ]; then
    [ -f "$PE_CANONICALIZER_SOURCE" ] && [ ! -L "$PE_CANONICALIZER_SOURCE" ] \
        || fail 'PE canonicalizer source is absent or ambiguous'
    verify_committed_test_source "$PE_CANONICALIZER_SOURCE"
    pe_canonicalizer_before="$(/usr/bin/sha256sum "$PE_CANONICALIZER_SOURCE")"
fi
if [ "$MODE" = windows-service-result-tests ]; then
    for source in "$WINDOWS_SERVICE_RESULT_SOURCE" "$WINDOWS_SERVICE_HASH_TEST"; do
        [ -f "$source" ] && [ ! -L "$source" ] || fail 'Windows service-result source is absent or ambiguous'
        verify_committed_test_source "$source"
    done
    windows_result_sources_before="$(/usr/bin/sha256sum "$WINDOWS_SERVICE_RESULT_SOURCE" "$WINDOWS_SERVICE_HASH_TEST")"
fi
if [ "$MODE" = fixed-archive-tests ]; then
    for source in "$FIXED_ARCHIVE_HELPER" \
        "$FIXED_ARCHIVE_MANIFEST" "$FIXED_ARCHIVE_WINDOWS_TOOLS" "$BASE_METADATA_TEST" "$BASE_METADATA_SOURCE" \
        "$FIXED_ARCHIVE_WIX_RETIRE"; do
        [ -f "$source" ] && [ ! -L "$source" ] || fail 'fixed-archive test source is absent or ambiguous'
        verify_committed_test_source "$source"
    done
    fixed_archive_sources_before="$(/usr/bin/sha256sum \
        "$FIXED_ARCHIVE_HELPER" \
        "$FIXED_ARCHIVE_MANIFEST" "$FIXED_ARCHIVE_WINDOWS_TOOLS" "$BASE_METADATA_TEST" "$BASE_METADATA_SOURCE" \
        "$FIXED_ARCHIVE_WIX_RETIRE")"
fi
FLUTTER_REPLAY_INPUT_SOURCE=
if [ "$MODE" = android-emulator-runtime ] && [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
    android_provider_source=$ANDROID_EMULATOR_SOURCE_COMMIT
    for contract in libs/libxdo-sys-stub/src/lib.rs \
        libs/libxdo-sys-stub/native/xdo.h libs/libxdo-sys-stub/native/xdo_version.h; do
        peer_blob="$(git_closed -C "$REPO_ROOT" rev-parse --verify "$ANDROID_RUNTIME_PEER_COMMIT:$contract")" \
            || fail 'selected Android peer lacks its input-provider contract'
        provider_blob="$(git_closed -C "$REPO_ROOT" rev-parse --verify "$android_provider_source:$contract")" \
            || fail 'Android input provider lacks its contract'
        [ "$peer_blob" = "$provider_blob" ] \
            || fail "Android peer and provider input contract differ: $contract"
    done
    printf 'ANDROID_PEER_INPUT_CONTRACT=pass peer_commit=%s provider_commit=%s files=3 equality=git-blob\n' \
        "$ANDROID_RUNTIME_PEER_COMMIT" "$android_provider_source"
fi
if [ "$FLUTTER_APP_REPLAY" -eq 1 ]; then
    FLUTTER_REPLAY_INPUT_SOURCE="$(git_closed -C "$REPO_ROOT" rev-parse --verify 'HEAD^{commit}')" \
        || fail 'cannot resolve the replay input-provider source'
    for replay_input_contract in \
        libs/libxdo-sys-stub/src/lib.rs \
        libs/libxdo-sys-stub/native/xdo.h \
        libs/libxdo-sys-stub/native/xdo_version.h; do
        app_input_blob="$(git_closed -C "$REPO_ROOT" rev-parse --verify "$FLUTTER_APP_COMMIT:$replay_input_contract")" \
            || fail "selected app lacks the replay input contract: $replay_input_contract"
        provider_input_blob="$(git_closed -C "$REPO_ROOT" rev-parse --verify "$FLUTTER_REPLAY_INPUT_SOURCE:$replay_input_contract")" \
            || fail "replay provider lacks its input contract: $replay_input_contract"
        [ "$app_input_blob" = "$provider_input_blob" ] \
            || fail "selected app and replay provider input contract differ: $replay_input_contract"
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 8 ]; then
            previous_input_blob="$(git_closed -C "$REPO_ROOT" rev-parse --verify "$DEBIAN_UPGRADE_APP_COMMIT:$replay_input_contract")" \
                || fail "upgrade baseline lacks its input contract: $replay_input_contract"
            [ "$previous_input_blob" = "$provider_input_blob" ] \
                || fail "upgrade baseline and replay provider input contract differ: $replay_input_contract"
        fi
    done
    printf 'LINUX_FLUTTER_REPLAY_INPUT_CONTRACT=pass app_commit=%s provider_commit=%s files=3 equality=git-blob\n' \
        "$FLUTTER_APP_COMMIT" "$FLUTTER_REPLAY_INPUT_SOURCE"
fi
vm_require_ssd "$INPUT_ROOT" "$RUN_ROOT"
reserve_verifier_run
if [ "$MODE" = android-emulator-app ] || [ "$MODE" = android-peer-build ] \
   || [ "$MODE" = linux-flutter-engine-build ] || [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
    VM_RESULT_ROOT="$ARTIFACT_PUBLICATION_STATE_ROOT/$FOCUSED_TEST_COMMIT"
fi
reserve_vm_storage
base_derivation_root=$INPUT_ROOT
canonical_base_before=
if [ "$BASE_READONLY_TEST" -eq 1 ]; then
    verify_debian_vm_base_metadata "$INPUT_ROOT/$IMAGE_NAME" "$SIZE_DEBIAN_SYSTEMD_SMOKE_IMAGE"
    verify_sha512 "$INPUT_ROOT/$IMAGE_NAME" "$SHA512_DEBIAN_SYSTEMD_SMOKE_IMAGE"
    canonical_base_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$INPUT_ROOT/$IMAGE_NAME"):$(/usr/bin/sha512sum "$INPUT_ROOT/$IMAGE_NAME")"
    base_derivation_root=$VM_TRANSIENT/base-inputs
    /usr/bin/mkdir -m 0700 -- "$base_derivation_root"
    /usr/bin/cp --reflink=auto --sparse=always -- "$INPUT_ROOT/$IMAGE_NAME" "$base_derivation_root/$IMAGE_NAME"
    /usr/bin/chmod 0444 -- "$base_derivation_root/$IMAGE_NAME"
    readonly BASE="$base_derivation_root/$IMAGE_NAME"
else
    readonly BASE="$INPUT_ROOT/$IMAGE_NAME"
fi
readonly BOOT_ROOT="$base_derivation_root/direct-boot-${VERIFIER_VM_KERNEL_RELEASE}"
readonly KERNEL="$BOOT_ROOT/vmlinuz"
readonly INITRD="$BOOT_ROOT/initrd.img"
if [ "$BASE_READONLY_TEST" -eq 1 ]; then
    for fixture in missing foreign identity; do
        scratch=$VM_TRANSIENT
        scratch_id=$VM_TRANSIENT_ID
        expected='cold boot derivation storage admission differs'
        case "$fixture" in
            missing) scratch=; expected='cold boot derivation requires an owned VM workspace' ;;
            foreign) scratch=$RUN; scratch_id=$RUN_ID ;;
            identity) scratch_id=0:0 ;;
        esac
        status=0
        (
            ulimit -f 8
            VERIFIER_VM_INPUT_ROOT="$base_derivation_root" \
                VERIFIER_VM_TRANSIENT_ROOT="$scratch" VERIFIER_VM_TRANSIENT_ID="$scratch_id" \
                VERIFIER_VM_MEMORY_MIB="$VM_MEMORY" "$BOOT_DERIVER"
        ) >"$RUN/boot-storage-$fixture.log" 2>&1 || status=$?
        [ "$status" -eq 1 ] \
            && /usr/bin/grep -Fxq "verifier-VM boot derivation: $expected" "$RUN/boot-storage-$fixture.log" \
            && [ ! -e "$BOOT_ROOT" ] && [ ! -L "$BOOT_ROOT" ] \
            || fail "cold boot storage refusal failed: $fixture"
    done
    printf 'VERIFIER_VM_BOOT_STORAGE_REFUSAL=pass cases=3 missing=refused foreign=refused identity=refused\n'
fi
engine_prepare_inputs_before=
engine_prepare_source_before=
if [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
    [ "$HOST_UID:$HOST_GID" = 1000:1000 ] || fail 'engine candidate consumer requires UID/GID 1000'
    verify_committed_test_source "$ENGINE_PREPARE_SOURCE"
    verify_committed_test_source "$ENGINE_RETIREMENT_PATCH"
    verify_committed_test_source "$ENGINE_RETIREMENT_TEST"
    verify_committed_test_source "$ENGINE_SETTINGS_TEST"
    verify_committed_test_source "$ENGINE_COMPOSITOR_TEST"
    engine_prepare_source_before="$(/usr/bin/sha256sum "$ENGINE_PREPARE_SOURCE" "$ENGINE_RETIREMENT_PATCH" "$ENGINE_RETIREMENT_TEST" "$ENGINE_SETTINGS_TEST" "$ENGINE_COMPOSITOR_TEST")"
    for input in \
        "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE" \
        "$ENGINE_GRAPH_ROOT/manifest.json:$SIZE_FLUTTER_ENGINE_GRAPH_MANIFEST:$SHA256_FLUTTER_ENGINE_GRAPH_MANIFEST" \
        "$ENGINE_METADATA_ROOT/manifest.json:$SIZE_FLUTTER_ENGINE_GIT_METADATA_MANIFEST:$SHA256_FLUTTER_ENGINE_GIT_METADATA_MANIFEST" \
        "$ENGINE_SYSROOTS_ROOT/manifest.json:$SIZE_FLUTTER_ENGINE_SYSROOTS_MANIFEST:$SHA256_FLUTTER_ENGINE_SYSROOTS_MANIFEST"; do
        path=${input%%:*}; remainder=${input#*:}; size=${remainder%%:*}; digest=${remainder#*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "engine preparation input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    engine_prepare_inputs_before="$(engine_prepare_input_inventory)" \
        || fail 'cannot inventory engine preparation inputs'
fi
if [ "$MODE" = android-frame-tests ] || [ "$MODE" = x11-display-tests ]; then
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$DEV_CHECK_IMAGE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'Android frame-test image archive authority differs'
    verify_sha256 "$DEV_CHECK_IMAGE_ARCHIVE" "$SHA256_DEV_CHECK_IMAGE_ARCHIVE"
    frame_inputs_before="$(android_frame_input_inventory)" \
        || fail 'Android frame-test inputs cannot be captured'
fi
verify_debian_vm_base_metadata "$BASE" "$SIZE_DEBIAN_SYSTEMD_SMOKE_IMAGE"
for input in "$DOCKER_BUNDLE:$SIZE_VERIFIER_VM_DOCKER_STATIC" \
    "$GIT_PACKAGE:$SIZE_VERIFIER_VM_GIT_PACKAGE"; do
    path=${input%:*}
    size=${input##*:}
    [ -f "$path" ] && [ ! -L "$path" ] \
        || fail "verifier-VM input is absent or symlinked: $path"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
      "$HOST_UID:$HOST_GID:400:1:$size" ] \
        || fail "verifier-VM input metadata differs: $path"
done
verify_sha512 "$BASE" "$SHA512_DEBIAN_SYSTEMD_SMOKE_IMAGE"
verify_sha256 "$DOCKER_BUNDLE" "$SHA256_VERIFIER_VM_DOCKER_STATIC"
verify_sha256 "$GIT_PACKAGE" "$SHA256_VERIFIER_VM_GIT_PACKAGE"
[ "$(/usr/bin/dpkg-deb --field "$GIT_PACKAGE" Package)" = git ] \
    && [ "$(/usr/bin/dpkg-deb --field "$GIT_PACKAGE" Version)" = \
         "$VERIFIER_VM_GIT_PACKAGE_VERSION" ] \
    && [ "$(/usr/bin/dpkg-deb --field "$GIT_PACKAGE" Architecture)" = amd64 ] \
    || fail 'authenticated verifier-VM Git package identity differs'
/usr/bin/qemu-img check -q "$BASE" || fail 'Debian verifier-VM base failed qcow2 validation'
if [ "$MODE" = hbb-common-fs ] || [ "$MODE" = cpace-recovery-tests ] \
   || [ "$MODE" = linux-pa-authority-tests ] || [ "$MODE" = linux-service-uid-tests ] \
   || [ "$MODE" = linux-systemd-notification-tests ] || [ "$MODE" = linux-ipc-parent-tests ]; then
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed focused-test input root metadata differs'
    if [ "$HBB_LOGIND_NATIVE" -eq 1 ]; then
        focused_input_files=(
            "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG"
            "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE"
            "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"
        )
    elif [[ "$MODE" = linux-service-uid-tests || "$MODE" = linux-systemd-notification-tests || "$MODE" = linux-ipc-parent-tests ]]; then
        focused_input_files=(
            "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE"
            "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"
        )
    elif [ "$MODE" = linux-pa-authority-tests ]; then
        focused_input_files=(
            "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG"
            "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE"
            "$PA_RUNTIME_CANDIDATE:$PA_RUNTIME_CANDIDATE_ARCHIVE_SIZE:$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256"
            "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"
        )
    else
        focused_input_files=(
            "$RUST_TEST_ARCHIVE:$SIZE_RUST_1_75:$SHA256_RUST_1_75"
            "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG"
            "$DEB_BUILDER_ARCHIVE:$DEB_BUILDER_IMAGE_ARCHIVE_SIZE:$SHA256_DEB_BUILDER_IMAGE_ARCHIVE"
            "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"
        )
    fi
    for input in "${focused_input_files[@]}"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        digest=${remainder#*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "sealed focused-test input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Package)" = virtiofsd ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Version)" = \
             "$VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Architecture)" = amd64 ] \
        || fail 'authenticated virtiofsd package identity differs'
    if [[ "$MODE" != linux-service-uid-tests && "$MODE" != linux-systemd-notification-tests && "$MODE" != linux-ipc-parent-tests ]]; then
        [ -d "$CARGO_VENDOR_ROOT" ] && [ ! -L "$CARGO_VENDOR_ROOT" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$CARGO_VENDOR_ROOT")" = \
                 "$HOST_UID:$HOST_GID:500" ] \
            || fail 'sealed Cargo vendor root metadata differs'
    fi
elif [ "$MODE" = apple-conform ]; then
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Apple-conformance input root metadata differs'
    for input in \
        "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG" \
        "$APPLE_CHECK_IMAGE_ARCHIVE:$SIZE_APPLE_CHECK_IMAGE_ARCHIVE:$SHA256_APPLE_CHECK_IMAGE_ARCHIVE" \
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        digest=${remainder#*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "sealed Apple-conformance input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Package)" = virtiofsd ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Version)" = \
             "$VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Architecture)" = amd64 ] \
        || fail 'authenticated virtiofsd package identity differs'
    [ -d "$CARGO_VENDOR_ROOT" ] && [ ! -L "$CARGO_VENDOR_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$CARGO_VENDOR_ROOT")" = \
             "$HOST_UID:$HOST_GID:500" ] \
        || fail 'sealed Apple-conformance Cargo vendor root metadata differs'
elif [ "$MODE" = android-rust-lifecycle-tests ]; then
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Android Rust-lifecycle input root metadata differs'
    rust_lifecycle_inputs=(
        "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG"
        "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE"
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    )
    rust_lifecycle_dirs=("$SEALED_INPUT_ROOT" "$ONLINE_INPUTS" "$CARGO_VENDOR_ROOT")
    rust_lifecycle_files=()
    if [[ "$RUST_TEST_PROFILE" = integration || "$RUST_TEST_PROFILE" = file-receive-caller || "$RUST_TEST_PROFILE" = remote-restart || "$RUST_TEST_PROFILE" = viewer-credentials || "$RUST_TEST_PROFILE" = viewer-resume || "$RUST_TEST_PROFILE" = local-file-listing || "$RUST_TEST_PROFILE" = android-client-drain || "$RUST_TEST_PROFILE" = cm-read-tick || "$RUST_TEST_PROFILE" = cm-file-log || "$RUST_TEST_PROFILE" = cm-duration || "$RUST_TEST_PROFILE" = idle-timeout || "$RUST_TEST_PROFILE" = option-ack || "$RUST_TEST_PROFILE" = windows-rust-check ]]; then
        rust_lifecycle_inputs+=(
            "$RUST_TEST_ARCHIVE:$SIZE_RUST_1_75:$SHA256_RUST_1_75"
            "$FLUTTER_MODEL_ARCHIVE:$SIZE_FLUTTER_PRESENTATION_CANDIDATE:$SHA256_FLUTTER_PRESENTATION_CANDIDATE"
            "$LLVM_TEST_ARCHIVE:$SIZE_LLVM_15_0_6:$SHA256_LLVM_15_0_6"
            "$DEB_BUILDER_ARCHIVE:$DEB_BUILDER_IMAGE_ARCHIVE_SIZE:$SHA256_DEB_BUILDER_IMAGE_ARCHIVE"
        )
        rust_lifecycle_dirs+=("$FLUTTER_PEER_CANDIDATE_ROOT" "$FLUTTER_MODEL_PUB_ROOT" "$FLUTTER_MODEL_PUB_CACHE")
    fi
    if [ "$RUST_TEST_PROFILE" = windows-rust-check ]; then
        rust_lifecycle_inputs+=("$ONLINE_INPUTS/rust-std-${RUST_VERSION}-x86_64-pc-windows-msvc.tar.xz:$SIZE_RUST_STD_WINDOWS_1_75:$SHA256_RUST_STD_WINDOWS_1_75")
        rust_lifecycle_dirs+=("$ONLINE_INPUTS/vcpkg/installed/x64-linux")
    fi
    for input in "${rust_lifecycle_inputs[@]}"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        digest=${remainder#*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "sealed Android Rust-lifecycle input metadata differs: $path"
        verify_sha256 "$path" "$digest"
        rust_lifecycle_files+=("$path")
    done
    if [[ "$RUST_TEST_PROFILE" = integration || "$RUST_TEST_PROFILE" = file-receive-caller || "$RUST_TEST_PROFILE" = remote-restart || "$RUST_TEST_PROFILE" = viewer-credentials || "$RUST_TEST_PROFILE" = viewer-resume || "$RUST_TEST_PROFILE" = local-file-listing || "$RUST_TEST_PROFILE" = android-client-drain || "$RUST_TEST_PROFILE" = cm-read-tick || "$RUST_TEST_PROFILE" = cm-file-log || "$RUST_TEST_PROFILE" = cm-duration || "$RUST_TEST_PROFILE" = idle-timeout || "$RUST_TEST_PROFILE" = option-ack || "$RUST_TEST_PROFILE" = windows-rust-check ]]; then
        [ -f "$FRB_CODEGEN" ] && [ ! -L "$FRB_CODEGEN" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$FRB_CODEGEN")" = \
                 "$HOST_UID:$HOST_GID:500:1:$SIZE_FLUTTER_PEER_FRB_CODEGEN" ] \
            || fail "sealed Android Rust-lifecycle executable metadata differs: $FRB_CODEGEN"
        verify_sha256 "$FRB_CODEGEN" "$SHA256_FLUTTER_PEER_FRB_CODEGEN"
        rust_lifecycle_files+=("$FRB_CODEGEN")
    fi
    readonly -a rust_lifecycle_inputs rust_lifecycle_dirs rust_lifecycle_files
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Package)" = virtiofsd ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Version)" = \
             "$VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Architecture)" = amd64 ] \
        || fail 'authenticated virtiofsd package identity differs'
    [ -d "$CARGO_VENDOR_ROOT" ] && [ ! -L "$CARGO_VENDOR_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$CARGO_VENDOR_ROOT")" = \
             "$HOST_UID:$HOST_GID:500" ] \
        || fail 'sealed Cargo vendor root metadata differs'
    if [[ "$RUST_TEST_PROFILE" = integration || "$RUST_TEST_PROFILE" = file-receive-caller || "$RUST_TEST_PROFILE" = remote-restart || "$RUST_TEST_PROFILE" = viewer-credentials || "$RUST_TEST_PROFILE" = viewer-resume || "$RUST_TEST_PROFILE" = local-file-listing || "$RUST_TEST_PROFILE" = android-client-drain || "$RUST_TEST_PROFILE" = cm-read-tick || "$RUST_TEST_PROFILE" = cm-file-log || "$RUST_TEST_PROFILE" = cm-duration || "$RUST_TEST_PROFILE" = idle-timeout || "$RUST_TEST_PROFILE" = option-ack || "$RUST_TEST_PROFILE" = windows-rust-check ]]; then
        [ -d "$FLUTTER_MODEL_PUB_CACHE" ] && [ ! -L "$FLUTTER_MODEL_PUB_CACHE" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$FLUTTER_MODEL_PUB_CACHE")" = \
                 "$HOST_UID:$HOST_GID:500" ] \
            || fail "sealed Pub cache is absent or its metadata differs: $FLUTTER_MODEL_PUB_CACHE"
    fi
elif [ "$MODE" = android-rust-target-check ]; then
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Android Rust target-check input root metadata differs'
    for input in \
        "$ANDROID_BUILDER_ARCHIVE:$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE:$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE" \
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        digest=${remainder#*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "sealed Android Rust target-check input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Package)" = virtiofsd ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Version)" = \
             "$VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Architecture)" = amd64 ] \
        || fail 'authenticated virtiofsd package identity differs'
    android_rust_target_input_inventory >/dev/null \
        || fail 'cannot inventory Android Rust target-check inputs'
elif [ "$MODE" = flutter-model-tests ]; then
    model_count_file=$SCRIPT_DIR/flutter-model-test-count.txt
    [ -f "$model_count_file" ] && [ ! -L "$model_count_file" ] \
        && [ "$(/usr/bin/stat -c '%h' -- "$model_count_file")" -eq 1 ] \
        && [ "$(/usr/bin/stat -c '%s' -- "$model_count_file")" -le 5 ] \
        || fail 'focused Flutter model-test count metadata differs'
    IFS= read -r FLUTTER_MODEL_TEST_COUNT < "$model_count_file" \
        || fail 'focused Flutter model-test count is unterminated'
    [[ "$FLUTTER_MODEL_TEST_COUNT" =~ ^[1-9][0-9]{0,3}$ ]] \
        && [ "$FLUTTER_MODEL_TEST_COUNT" -le 4096 ] \
        && [ "$(/usr/bin/stat -c '%s' -- "$model_count_file")" -eq \
             "$(( ${#FLUTTER_MODEL_TEST_COUNT} + 1 ))" ] \
        || fail 'focused Flutter model-test count is malformed'
    readonly FLUTTER_MODEL_TEST_COUNT
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed focused-test input root metadata differs'
    for directory in "$SEALED_INPUT_ROOT" "$FLUTTER_PEER_CANDIDATE_ROOT" "$FLUTTER_MODEL_PUB_ROOT"; do
        [ -d "$directory" ] && [ ! -L "$directory" ] \
            && [ "$(/usr/bin/readlink -f -- "$directory")" = "$directory" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$directory")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'focused Flutter candidate input parent differs'
    done
    flutter_inputs=(
        "$FLUTTER_MODEL_ARCHIVE:$SIZE_FLUTTER_PRESENTATION_CANDIDATE:$SHA256_FLUTTER_PRESENTATION_CANDIDATE"
        "$DEB_BUILDER_ARCHIVE:$DEB_BUILDER_IMAGE_ARCHIVE_SIZE:$SHA256_DEB_BUILDER_IMAGE_ARCHIVE"
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    )
    if [[ "$FLUTTER_TEST_PROFILE" = models || "$FLUTTER_TEST_PROFILE" = connect-password || "$FLUTTER_TEST_PROFILE" = credential-dialog || "$FLUTTER_TEST_PROFILE" = terminal-output || "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = cm-duration || "$FLUTTER_TEST_PROFILE" = desktop-theme || "$FLUTTER_TEST_PROFILE" = peer-data || "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = file-search || "$FLUTTER_TEST_PROFILE" = file-columns || "$FLUTTER_TEST_PROFILE" = screenshot-save || "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes || "$FLUTTER_TEST_PROFILE" = floating-position || "$FLUTTER_TEST_PROFILE" = virtual-joystick || "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons || "$FLUTTER_TEST_PROFILE" = restart-dialog || "$FLUTTER_TEST_PROFILE" = custom-scale || "$FLUTTER_TEST_PROFILE" = trackpad-speed || "$FLUTTER_TEST_PROFILE" = audio-input || "$FLUTTER_TEST_PROFILE" = reconnect || "$FLUTTER_TEST_PROFILE" = connection-page || "$FLUTTER_TEST_PROFILE" = status-refresh || "$FLUTTER_TEST_PROFILE" = credential-badge || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = tab-selection || "$FLUTTER_TEST_PROFILE" = file-navigation || "$FLUTTER_TEST_PROFILE" = directory-ordering || "$FLUTTER_TEST_PROFILE" = modifier-release || "$FLUTTER_TEST_PROFILE" = auto-disconnect || "$FLUTTER_TEST_PROFILE" = combo-box || "$FLUTTER_TEST_PROFILE" = image-quality ]]; then
        flutter_inputs+=(
            "$RUST_TEST_ARCHIVE:$SIZE_RUST_1_75:$SHA256_RUST_1_75"
            "$LLVM_TEST_ARCHIVE:$SIZE_LLVM_15_0_6:$SHA256_LLVM_15_0_6"
            "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG"
        )
    fi
    for input in "${flutter_inputs[@]}"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        digest=${remainder#*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "sealed focused-test input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    if [[ "$FLUTTER_TEST_PROFILE" = models || "$FLUTTER_TEST_PROFILE" = connect-password || "$FLUTTER_TEST_PROFILE" = credential-dialog || "$FLUTTER_TEST_PROFILE" = terminal-output || "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = cm-duration || "$FLUTTER_TEST_PROFILE" = desktop-theme || "$FLUTTER_TEST_PROFILE" = peer-data || "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = file-search || "$FLUTTER_TEST_PROFILE" = file-columns || "$FLUTTER_TEST_PROFILE" = screenshot-save || "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes || "$FLUTTER_TEST_PROFILE" = floating-position || "$FLUTTER_TEST_PROFILE" = virtual-joystick || "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons || "$FLUTTER_TEST_PROFILE" = restart-dialog || "$FLUTTER_TEST_PROFILE" = custom-scale || "$FLUTTER_TEST_PROFILE" = trackpad-speed || "$FLUTTER_TEST_PROFILE" = audio-input || "$FLUTTER_TEST_PROFILE" = reconnect || "$FLUTTER_TEST_PROFILE" = connection-page || "$FLUTTER_TEST_PROFILE" = status-refresh || "$FLUTTER_TEST_PROFILE" = credential-badge || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = tab-selection || "$FLUTTER_TEST_PROFILE" = file-navigation || "$FLUTTER_TEST_PROFILE" = directory-ordering || "$FLUTTER_TEST_PROFILE" = modifier-release || "$FLUTTER_TEST_PROFILE" = auto-disconnect || "$FLUTTER_TEST_PROFILE" = combo-box || "$FLUTTER_TEST_PROFILE" = image-quality ]]; then
        [ -f "$FRB_CODEGEN" ] && [ ! -L "$FRB_CODEGEN" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$FRB_CODEGEN")" = \
                 "$HOST_UID:$HOST_GID:500:1:$SIZE_FLUTTER_PEER_FRB_CODEGEN" ] \
            || fail "sealed focused-test executable metadata differs: $FRB_CODEGEN"
        verify_sha256 "$FRB_CODEGEN" "$SHA256_FLUTTER_PEER_FRB_CODEGEN"
        [ -d "$CARGO_VENDOR_ROOT" ] && [ ! -L "$CARGO_VENDOR_ROOT" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$CARGO_VENDOR_ROOT")" = \
                 "$HOST_UID:$HOST_GID:500" ] \
            || fail 'sealed Cargo vendor root metadata differs'
    fi
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Package)" = virtiofsd ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Version)" = \
             "$VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Architecture)" = amd64 ] \
        || fail 'authenticated virtiofsd package identity differs'
    [ -d "$FLUTTER_MODEL_PUB_CACHE" ] && [ ! -L "$FLUTTER_MODEL_PUB_CACHE" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$FLUTTER_MODEL_PUB_CACHE")" = \
             "$HOST_UID:$HOST_GID:500" ] \
        || fail 'sealed Pub-cache root metadata differs'
elif [ "$MODE" = android-owner-tests ]; then
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Android owner-state input root metadata differs'
    [ -d "$ONLINE_INPUTS/gradle-home" ] && [ ! -L "$ONLINE_INPUTS/gradle-home" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS/gradle-home")" = \
             "$HOST_UID:$HOST_GID:500" ] \
        || fail 'sealed Android owner-state Gradle root metadata differs'
    for input in \
        "$ANDROID_BUILDER_ARCHIVE:$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE:$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE" \
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        digest=${remainder#*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "sealed Android owner-state input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Package)" = virtiofsd ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Version)" = \
             "$VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Architecture)" = amd64 ] \
        || fail 'authenticated virtiofsd package identity differs'
    [ "${#ANDROID_OWNER_KOTLIN_JARS[@]}" -eq 8 ] \
        || fail 'focused Android owner-state Kotlin compiler closure differs'
    android_owner_input_inventory >/dev/null \
        || fail 'cannot inventory focused Android owner-state inputs'
elif [ "$MODE" = android-peer-build ] || [ "$MODE" = cm-file-replay ]; then
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = "$HOST_UID:$HOST_GID:700" ] \
        && [ -d "$CARGO_VENDOR_ROOT" ] && [ ! -L "$CARGO_VENDOR_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$CARGO_VENDOR_ROOT")" = "$HOST_UID:$HOST_GID:500" ] \
        || fail 'sealed Android peer input root authority differs'
    for input in \
        "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
        "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG" \
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        digest=${remainder#*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "sealed Android peer input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    if [ "$MODE" = cm-file-replay ]; then
        cm_pa_input_inventory >/dev/null
    fi
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
elif [ "$MODE" = android-emulator-runtime ]; then
    [ -d "$SEALED_INPUT_ROOT" ] && [ ! -L "$SEALED_INPUT_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$SEALED_INPUT_ROOT")" = \
             "$SEALED_INPUT_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$SEALED_INPUT_ROOT")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Android runtime authority root metadata differs'
    [ -d "$PROJECT_STORAGE/online/candidates" ] \
        && [ ! -L "$PROJECT_STORAGE/online/candidates" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$PROJECT_STORAGE/online/candidates")" = "$HOST_UID:$HOST_GID:700" ] \
        || fail 'Android runtime candidate namespace metadata differs'
    [ -d "$ANDROID_EMULATOR_CANDIDATE_ROOT" ] \
        && [ ! -L "$ANDROID_EMULATOR_CANDIDATE_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ANDROID_EMULATOR_CANDIDATE_ROOT")" = "$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/find "$ANDROID_EMULATOR_CANDIDATE_ROOT" \
            -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C /usr/bin/sort)" = \
             $'emulator-linux_x64-'"${ANDROID_EMULATOR_ARCHIVE_BUILD}"$'.zip\nflutter-maven\nrust-std-1.75-x86_64-linux-android.tar.xz\nvcpkg\nx86_64-'"${ANDROID_EMULATOR_SYSTEM_IMAGE_API}"'_r'"${ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE_REVISION}"'.zip' ] \
        || fail 'Android runtime candidate closure namespace differs'
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Android runtime input root metadata differs'
    [ -d "$ONLINE_INPUTS/android-sdk" ] \
        && [ ! -L "$ONLINE_INPUTS/android-sdk" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ONLINE_INPUTS/android-sdk")" = "$HOST_UID:$HOST_GID:555" ] \
        && [ -d "$ONLINE_INPUTS/android-sdk/platform-tools" ] \
        && [ ! -L "$ONLINE_INPUTS/android-sdk/platform-tools" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ONLINE_INPUTS/android-sdk/platform-tools")" = \
             "$HOST_UID:$HOST_GID:555" ] \
        || fail 'sealed Android runtime SDK directory metadata differs'
    [ -d "$CARGO_VENDOR_ROOT" ] && [ ! -L "$CARGO_VENDOR_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$CARGO_VENDOR_ROOT")" = \
             "$HOST_UID:$HOST_GID:500" ] \
        && [ -d "$ONLINE_INPUTS/xvfb-debs" ] \
        && [ ! -L "$ONLINE_INPUTS/xvfb-debs" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ONLINE_INPUTS/xvfb-debs")" = "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Android peer build/runtime directories differ'
    for input in \
        "$ANDROID_EMULATOR_ARCHIVE:$SIZE_ANDROID_EMULATOR_LINUX_X64:$SHA256_ANDROID_EMULATOR_LINUX_X64:400" \
        "$ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE:$SIZE_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64:$SHA256_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64:400" \
        "$ANDROID_EMULATOR_ADB:$SIZE_ANDROID_PLATFORM_TOOLS_ADB_37_0_1:$SHA256_ANDROID_PLATFORM_TOOLS_ADB_37_0_1:555" \
        "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE:400" \
        "$ANDROID_BUILDER_ARCHIVE:$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE:$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE:400" \
        "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG:400" \
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE:400"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        remainder=${remainder#*:}
        digest=${remainder%%:*}
        mode=${remainder##*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:$mode:1:$size" ] \
            || fail "sealed Android runtime input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Package)" = virtiofsd ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Version)" = \
             "$VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Architecture)" = amd64 ] \
        || fail 'authenticated virtiofsd package identity differs'
    android_emulator_runtime_input_inventory >/dev/null \
        || fail 'cannot inventory the sealed Android runtime inputs'
elif [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ]; then
    [ -d "$SEALED_INPUT_ROOT" ] && [ ! -L "$SEALED_INPUT_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$SEALED_INPUT_ROOT")" = \
             "$SEALED_INPUT_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$SEALED_INPUT_ROOT")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Android emulator authority root metadata differs'
    [ -d "$PROJECT_STORAGE/online/candidates" ] \
        && [ ! -L "$PROJECT_STORAGE/online/candidates" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$PROJECT_STORAGE/online/candidates")" = "$HOST_UID:$HOST_GID:700" ] \
        || fail 'Android emulator candidate namespace metadata differs'
    [ -d "$ANDROID_EMULATOR_CANDIDATE_ROOT" ] \
        && [ ! -L "$ANDROID_EMULATOR_CANDIDATE_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ANDROID_EMULATOR_CANDIDATE_ROOT")" = "$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/find "$ANDROID_EMULATOR_CANDIDATE_ROOT" \
            -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C /usr/bin/sort)" = \
             $'emulator-linux_x64-'"${ANDROID_EMULATOR_ARCHIVE_BUILD}"$'.zip\nflutter-maven\nrust-std-1.75-x86_64-linux-android.tar.xz\nvcpkg\nx86_64-'"${ANDROID_EMULATOR_SYSTEM_IMAGE_API}"'_r'"${ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE_REVISION}"'.zip' ] \
        || fail 'Android emulator candidate closure namespace differs'
    [ -d "$ANDROID_EMULATOR_FLUTTER_MAVEN" ] \
        && [ ! -L "$ANDROID_EMULATOR_FLUTTER_MAVEN" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ANDROID_EMULATOR_FLUTTER_MAVEN")" = "$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/find "$ANDROID_EMULATOR_FLUTTER_MAVEN" \
            -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C /usr/bin/sort)" = \
             $'flutter_embedding_release-'"${FLUTTER_ANDROID_MAVEN_VERSION}"$'.jar\nflutter_embedding_release-'"${FLUTTER_ANDROID_MAVEN_VERSION}"$'.pom\nx86_64_release-'"${FLUTTER_ANDROID_MAVEN_VERSION}"$'.jar\nx86_64_release-'"${FLUTTER_ANDROID_MAVEN_VERSION}"'.pom' ] \
        || fail 'Android emulator Flutter Maven candidate namespace differs'
    [ -d "$ANDROID_EMULATOR_CANDIDATE_ROOT/vcpkg" ] \
        && [ ! -L "$ANDROID_EMULATOR_CANDIDATE_ROOT/vcpkg" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ANDROID_EMULATOR_CANDIDATE_ROOT/vcpkg")" = "$HOST_UID:$HOST_GID:700" ] \
        && [ -d "$ANDROID_EMULATOR_CANDIDATE_ROOT/vcpkg/installed" ] \
        && [ ! -L "$ANDROID_EMULATOR_CANDIDATE_ROOT/vcpkg/installed" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ANDROID_EMULATOR_CANDIDATE_ROOT/vcpkg/installed")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        && [ -d "$ANDROID_EMULATOR_X86_VCPKG" ] \
        && [ ! -L "$ANDROID_EMULATOR_X86_VCPKG" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ANDROID_EMULATOR_X86_VCPKG")" = "$HOST_UID:$HOST_GID:500" ] \
        || fail 'Android emulator x86_64 native candidate namespace differs'
    /usr/bin/python3 -I -S "$SCRIPT_DIR/online-input-provenance.py" verify-subtree \
        --tree "$ANDROID_EMULATOR_X86_VCPKG" \
        --expected "$SHA256_ANDROID_EMULATOR_VCPKG_X64_ANDROID_CLOSURE_V1" \
        || fail 'Android emulator x86_64 native candidate closure differs'
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Android emulator input root metadata differs'
    [ -d "$ONLINE_INPUTS/android-sdk" ] \
        && [ ! -L "$ONLINE_INPUTS/android-sdk" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ONLINE_INPUTS/android-sdk")" = "$HOST_UID:$HOST_GID:555" ] \
        && [ -d "$ONLINE_INPUTS/android-sdk/platform-tools" ] \
        && [ ! -L "$ONLINE_INPUTS/android-sdk/platform-tools" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
            "$ONLINE_INPUTS/android-sdk/platform-tools")" = \
             "$HOST_UID:$HOST_GID:555" ] \
        || fail 'sealed Android platform-tools directory metadata differs'
    for input in \
        "$ANDROID_EMULATOR_ARCHIVE:$SIZE_ANDROID_EMULATOR_LINUX_X64:$SHA256_ANDROID_EMULATOR_LINUX_X64:400" \
        "$ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE:$SIZE_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64:$SHA256_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64:400" \
        "$ANDROID_EMULATOR_X86_STD:$SIZE_RUST_STD_ANDROID_X86_64_1_75:$SHA256_RUST_STD_ANDROID_X86_64_1_75:400" \
        "$ANDROID_EMULATOR_FLUTTER_EMBEDDING_JAR:$SIZE_FLUTTER_ANDROID_EMBEDDING_RELEASE_JAR:$SHA256_FLUTTER_ANDROID_EMBEDDING_RELEASE_JAR:400" \
        "$ANDROID_EMULATOR_FLUTTER_EMBEDDING_POM:$SIZE_FLUTTER_ANDROID_EMBEDDING_RELEASE_POM:$SHA256_FLUTTER_ANDROID_EMBEDDING_RELEASE_POM:400" \
        "$ANDROID_EMULATOR_FLUTTER_X86_64_JAR:$SIZE_FLUTTER_ANDROID_X86_64_RELEASE_JAR:$SHA256_FLUTTER_ANDROID_X86_64_RELEASE_JAR:400" \
        "$ANDROID_EMULATOR_FLUTTER_X86_64_POM:$SIZE_FLUTTER_ANDROID_X86_64_RELEASE_POM:$SHA256_FLUTTER_ANDROID_X86_64_RELEASE_POM:400" \
        "$ANDROID_EMULATOR_ADB:$SIZE_ANDROID_PLATFORM_TOOLS_ADB_37_0_1:$SHA256_ANDROID_PLATFORM_TOOLS_ADB_37_0_1:555" \
        "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE:400" \
        "$ANDROID_BUILDER_ARCHIVE:$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE:$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE:400" \
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE:400"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        remainder=${remainder#*:}
        digest=${remainder%%:*}
        mode=${remainder##*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:$mode:1:$size" ] \
            || fail "sealed Android emulator input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Package)" = virtiofsd ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Version)" = \
             "$VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Architecture)" = amd64 ] \
        || fail 'authenticated virtiofsd package identity differs'
    android_emulator_input_inventory >/dev/null \
        || fail 'cannot inventory the sealed Android emulator inputs'
elif [ "$MODE" = flutter-peer-presentation ]; then
    [ -d "$SEALED_INPUT_ROOT" ] && [ ! -L "$SEALED_INPUT_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$SEALED_INPUT_ROOT")" = "$SEALED_INPUT_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$SEALED_INPUT_ROOT")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Flutter-peer authority root metadata differs'
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Flutter-peer input root metadata differs'
    if [ "$FLUTTER_PEER_CANDIDATE" -eq 1 ]; then
        [ -d "$FLUTTER_PEER_CANDIDATE_ROOT" ] \
            && [ ! -L "$FLUTTER_PEER_CANDIDATE_ROOT" ] \
            && [ "$(/usr/bin/readlink -f -- "$FLUTTER_PEER_CANDIDATE_ROOT")" = "$FLUTTER_PEER_CANDIDATE_ROOT" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- \
                "$FLUTTER_PEER_CANDIDATE_ROOT")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'candidate Flutter SDK authority root differs'
        [ -d "$FLUTTER_PEER_CANDIDATE_PUB_ROOT" ] \
            && [ ! -L "$FLUTTER_PEER_CANDIDATE_PUB_ROOT" ] \
            && [ "$(/usr/bin/readlink -f -- "$FLUTTER_PEER_CANDIDATE_PUB_ROOT")" = "$FLUTTER_PEER_CANDIDATE_PUB_ROOT" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$FLUTTER_PEER_CANDIDATE_PUB_ROOT")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'candidate Flutter Pub authority root differs'
    fi
    for input in \
        "$RUST_TEST_ARCHIVE:$SIZE_RUST_1_75:$SHA256_RUST_1_75" \
        "$FLUTTER_PEER_FLUTTER_ARCHIVE:$FLUTTER_PEER_FLUTTER_SIZE:$FLUTTER_PEER_FLUTTER_SHA256" \
        "$LLVM_TEST_ARCHIVE:$SIZE_LLVM_15_0_6:$SHA256_LLVM_15_0_6" \
        "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG" \
        "$DEB_BUILDER_ARCHIVE:$DEB_BUILDER_IMAGE_ARCHIVE_SIZE:$SHA256_DEB_BUILDER_IMAGE_ARCHIVE" \
        "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        digest=${remainder#*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "sealed Flutter-peer input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    [ -f "$FRB_CODEGEN" ] && [ ! -L "$FRB_CODEGEN" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$FRB_CODEGEN")" = \
             "$HOST_UID:$HOST_GID:500:1:$SIZE_FLUTTER_PEER_FRB_CODEGEN" ] \
        || fail "sealed Flutter-peer executable metadata differs: $FRB_CODEGEN"
    verify_sha256 "$FRB_CODEGEN" "$SHA256_FLUTTER_PEER_FRB_CODEGEN"
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Package)" = virtiofsd ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Version)" = \
             "$VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Architecture)" = amd64 ] \
        || fail 'authenticated virtiofsd package identity differs'
    [ -d "$FLUTTER_PEER_PUB_CACHE_ROOT" ] && [ ! -L "$FLUTTER_PEER_PUB_CACHE_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$FLUTTER_PEER_PUB_CACHE_ROOT")" = \
             "$HOST_UID:$HOST_GID:500" ] \
        || fail 'sealed selected Flutter-peer Pub-cache root metadata differs'
    [ -d "$CARGO_VENDOR_ROOT" ] && [ ! -L "$CARGO_VENDOR_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$CARGO_VENDOR_ROOT")" = \
             "$HOST_UID:$HOST_GID:500" ] \
        || fail 'sealed Flutter-peer Cargo vendor root metadata differs'
elif [ "$MODE" = rust-audit ]; then
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Rust-audit input root metadata differs'
    for input in \
        "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG" \
        "$RUST_AUDIT_IMAGE_ARCHIVE:$SIZE_RUST_AUDIT_IMAGE_ARCHIVE:$SHA256_RUST_AUDIT_IMAGE_ARCHIVE" \
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"; do
        path=${input%%:*}
        remainder=${input#*:}
        size=${remainder%%:*}
        digest=${remainder#*:}
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
                 "$HOST_UID:$HOST_GID:400:1:$size" ] \
            || fail "sealed Rust-audit input metadata differs: $path"
        verify_sha256 "$path" "$digest"
    done
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Package)" = virtiofsd ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Version)" = \
             "$VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$VIRTIOFSD_PACKAGE" Architecture)" = amd64 ] \
        || fail 'authenticated virtiofsd package identity differs'
    [ -d "$CARGO_VENDOR_ROOT" ] && [ ! -L "$CARGO_VENDOR_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$CARGO_VENDOR_ROOT")" = \
             "$HOST_UID:$HOST_GID:500" ] \
        || fail 'sealed Cargo vendor root metadata differs'
elif [ "$MODE" = dart-audit ]; then
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed Dart-audit input root metadata differs'
    [ -f "$DART_AUDIT_IMAGE_ARCHIVE" ] && [ ! -L "$DART_AUDIT_IMAGE_ARCHIVE" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$DART_AUDIT_IMAGE_ARCHIVE")" = \
             "$HOST_UID:$HOST_GID:400:1:$SIZE_DART_AUDIT_IMAGE_ARCHIVE" ] \
        || fail 'sealed Dart-audit image archive metadata differs'
    verify_sha256 "$DART_AUDIT_IMAGE_ARCHIVE" "$SHA256_DART_AUDIT_IMAGE_ARCHIVE"
fi
/usr/bin/python3 -I -S - "$BASE" <<'PY'
import json
import subprocess
import sys

data = json.loads(
    subprocess.check_output(
        ["/usr/bin/qemu-img", "info", "--output=json", sys.argv[1]],
        text=True,
    )
)
if data.get("format") != "qcow2" or data.get("backing-filename") is not None:
    raise SystemExit("verifier-VM base is not one standalone qcow2 image")
if data.get("virtual-size") != 3 * 1024 * 1024 * 1024:
    raise SystemExit("verifier-VM base virtual size differs")
PY
for source in "$OUTER_SOURCE" "$GUEST_SCRIPT" "$ENTRY_PREFLIGHT" "$VERIFY_SCRIPT" "$VERIFY_RELEASE_SOURCE" "$RELEASE_PARENT_SOURCE" "$RELEASE_PUBLISHER_SOURCE" "$RELEASE_FINALIZER_SOURCE" "$RELEASE_WORKSPACE_RUNTIME_TEST" "$RUN_ADMISSION_TEST" "$ANDROID_PEER_ARTIFACT_SOURCE" "$ANDROID_PEER_ARTIFACT_TEST" "$ANDROID_RUNTIME_PROGRESS_TEST" "$FORK_VERSION_SOURCE" "$APPLE_CHECK_SOURCE" "$FLUTTER_PEER_SOURCE" "$FLUTTER_TOOLS_FINALIZER_SOURCE" "$VERIFY_SCAN_SOURCE" "$FRB_CODEGEN_SOURCE" \
    "$DART_VERIFY_SOURCE" "$SMOKE_SERVER_SOURCE" "${AUTHORITY_GATE_SOURCES[@]}" "$RUST_AUDIT_SOURCE" "$RUST_AUDIT_POLICY_SOURCE" "$RUST_AUDIT_CHECKER" "$RUST_AUDIT_DOCKERFILE_SOURCE" \
    "$ANDROID_KEYSTORE_SOURCE" "$ANDROID_KEYSTORE_INNER" "$ANDROID_KEYSTORE_CHECKER" \
    "$ANDROID_BUILDER_SOURCE" "$ANDROID_APK_BUILD_SOURCE" "$ANDROID_BUILDER_CHECKER" \
    "$ANDROID_GRADLE_SOURCE" "$ANDROID_GRADLE_CHECKER" \
    "$ANDROID_BUILDER_IMAGE_CHECKER" "$DEB_BUILDER_IMAGE_CHECKER" \
    "$DEBIAN_BUILDER_SOURCE" "$DEBIAN_BUILDER_AUTHORITY_CHECKER" \
    "$SYSTEMD_RUNTIME_LIBS_SOURCE" "$SYSTEMD_LIFECYCLE_GUEST_SOURCE" \
    "$SYSTEMD_LOGINCTL_SOURCE" "$DEBIAN_PACKAGE_AUTHORITY_SOURCE" \
    "$SYSTEMD_UNIT_SOURCE" "$DEV_CHECK_DOCKERFILE_SOURCE" \
    "$WIN_HELPER_IMAGE_CHECKER" "$WINDOWS_HELPER_AUTHORITY_CHECKER" \
    "$WINDOWS_HELPER_RUNTIME_TEST" \
    "$ANDROID_BUILDER_DOCKERFILE" "$DEB_BUILDER_DOCKERFILE" \
    "$WIN_HELPER_DOCKERFILE" "$BUILDER_BOOTSTRAP_SEAL_DOCKERFILE" \
    "$ANDROID_BUILDER_CERTIFICATION_DOCKERFILE" \
    "$DEB_BUILDER_CERTIFICATION_DOCKERFILE" "$WIN_HELPER_CERTIFICATION_DOCKERFILE" \
    "$WINDOWS_HELPER_RUNTIME_SOURCE" "$WINDOWS_HELPER_EXTRACTOR" \
    "$WINDOWS_GOLDEN_INSPECTOR" "$WINDOWS_BUILD_SOURCE" \
    "$WINDOWS_PROVISION_SOURCE" "$WINDOWS_GOLDEN_SOURCE" \
    "$ANDROID_RUST_SOURCE" "$ANDROID_EMULATOR_BOOT_SOURCE" \
    "$ANDROID_EMULATOR_APP_SOURCE" "$ANDROID_EMULATOR_RUNTIME_SOURCE" \
    "$ANDROID_RECENTS_DRIVER_SOURCE" \
    "$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES" \
    "$ANDROID_EMULATOR_APK_VERIFIER" "$ANDROID_APK_MANIFEST_VERIFIER" \
    "$ARTIFACT_RESULT_PUBLISHER_SOURCE" \
    "$OFFLINE_IMAGE_PROVENANCE_SOURCE" "$ONLINE_FETCH_SOURCE" \
    "$ONLINE_FETCH_VM_SOURCE" "$ONLINE_FETCH_VM_GUEST_SOURCE" \
    "$ONLINE_FETCH_ENTRY_PREFLIGHT" "$ONLINE_FETCH_AUTHORITY_CHECKER" \
    "$ONLINE_FETCH_RENAME_CHECKER" \
    "$DART_AUDIT_SOURCE" "$DART_AUDIT_RESULT_SOURCE" \
    "$DART_AUDIT_CHECKER" \
    "$LINUX_FLUTTER_ARTIFACT_SOURCE" "$LINUX_FLUTTER_ARTIFACT_TEST" \
    "$REQUIREMENTS_SOURCE" "$HARDENING_SOURCE" \
    "$BOOT_DERIVER" "$BASE_METADATA_SOURCE" "$CAPTURE_HELPER" "$CLEANUP_HELPER" "$VIRTIOFSD_LAUNCHER" \
    "$LIB_SOURCE" "$PIN_SOURCE"; do
    [ -f "$source" ] && [ ! -L "$source" ] \
        || fail "verifier-VM source is absent or symlinked: $source"
    if [ "$MODE" != debian-systemd-lifecycle ]; then
        verify_committed_test_source "$source"
    fi
done
ANDROID_EMULATOR_OBSERVER_DEPENDENCIES_SHA256="$(/usr/bin/sha256sum \
    "$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES" | /usr/bin/awk '{ print $1 }')" \
    || fail 'cannot digest the Android frame-observer dependency manifest'
[[ "$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES_SHA256" =~ ^[0-9a-f]{64}$ ]] \
    || fail 'Android frame-observer dependency manifest digest is malformed'
readonly ANDROID_EMULATOR_OBSERVER_DEPENDENCIES_SHA256
[ -x "$GUEST_SCRIPT" ] && [ -x "$ENTRY_PREFLIGHT" ] && [ -x "$VERIFY_SCRIPT" ] \
    && [ -x "$VERIFY_RELEASE_SOURCE" ] \
    && [ -x "$RELEASE_PARENT_SOURCE" ] \
    && [ -x "$RELEASE_PUBLISHER_SOURCE" ] \
    && [ -x "$RELEASE_FINALIZER_SOURCE" ] \
    && [ -x "$RELEASE_WORKSPACE_RUNTIME_TEST" ] \
    && [ -x "$FRB_CODEGEN_SOURCE" ] \
    && [ -x "$FLUTTER_PEER_SOURCE" ] \
    && [ -x "$DART_VERIFY_SOURCE" ] \
    && [ -x "$SMOKE_SERVER_SOURCE" ] \
    && [ -x "$RUST_AUDIT_SOURCE" ] \
    && [ -x "$ANDROID_KEYSTORE_SOURCE" ] \
    && [ -x "$ANDROID_BUILDER_SOURCE" ] \
    && [ -x "$ANDROID_GRADLE_SOURCE" ] \
    && [ -x "$DEBIAN_BUILDER_SOURCE" ] \
    && [ -x "$SYSTEMD_RUNTIME_LIBS_SOURCE" ] \
    && [ -x "$SYSTEMD_LIFECYCLE_GUEST_SOURCE" ] \
    && [ -x "$SYSTEMD_LOGINCTL_SOURCE" ] \
    && [ -x "$ANDROID_RUST_SOURCE" ] \
    && [ -x "$ANDROID_EMULATOR_APP_SOURCE" ] \
    && [ -x "$ANDROID_EMULATOR_RUNTIME_SOURCE" ] \
    && [ -x "$DART_AUDIT_SOURCE" ] \
    && [ -x "$WINDOWS_HELPER_RUNTIME_TEST" ] \
    && [ -x "$CAPTURE_HELPER" ] && [ -x "$CLEANUP_HELPER" ] \
    || fail 'verifier-VM scripts must be executable'
[ -x "$BOOT_DERIVER" ] || fail 'verifier-VM boot deriver must be executable'
[ "$MODE" = authority-smoke ] || [ "$MODE" = debian-systemd-lifecycle ] \
    || [ -x "$VIRTIOFSD_LAUNCHER" ] \
    || fail 'sealed-input virtiofsd launcher must be executable'
[ "$VM_WRITES_INPUTS" -eq 1 ] || [ "$base_derivation_root" != "$INPUT_ROOT" ] || [ -d "$BOOT_ROOT" ] \
    || fail 'there is no boot cache for this kernel; derive it from the main checkout, or test a changed deriver with --base-readonly-test'
VERIFIER_VM_INPUT_ROOT="$base_derivation_root" \
    VERIFIER_VM_TRANSIENT_ROOT="$VM_TRANSIENT" VERIFIER_VM_TRANSIENT_ID="$VM_TRANSIENT_ID" \
    VERIFIER_VM_MEMORY_MIB="$VM_MEMORY" "$BOOT_DERIVER"
[ -d "$BOOT_ROOT" ] && [ ! -L "$BOOT_ROOT" ] \
    || fail 'direct-boot cache is absent or ambiguous'
[ "$(/usr/bin/stat -c '%u:%g:%a' -- "$BOOT_ROOT")" = "$HOST_UID:$HOST_GID:500" ] \
    || fail 'direct-boot cache directory metadata differs'
[ "$(/usr/bin/find "$BOOT_ROOT" -mindepth 1 -maxdepth 1 -printf x)" = xx ] \
    || fail 'direct-boot cache inventory differs'
for input in "$KERNEL:$SIZE_VERIFIER_VM_KERNEL" "$INITRD:$SIZE_VERIFIER_VM_INITRD"; do
    path=${input%:*}
    size=${input##*:}
    [ -f "$path" ] && [ ! -L "$path" ] \
        || fail "direct-boot input is absent or symlinked: $path"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
      "$HOST_UID:$HOST_GID:400:1:$size" ] \
        || fail "direct-boot input metadata differs: $path"
done
verify_sha256 "$KERNEL" "$SHA256_VERIFIER_VM_KERNEL"
verify_sha256 "$INITRD" "$SHA256_VERIFIER_VM_INITRD"

RUST_TEST_SOURCE_COMMIT=$FOCUSED_TEST_COMMIT
RUST_TEST_SOURCE_TREE=$FOCUSED_TEST_TREE
RUST_TEST_SOURCE_ARCHIVE_SHA256=
APPLE_SOURCE_COMMIT=$FOCUSED_TEST_COMMIT
APPLE_SOURCE_TREE=$FOCUSED_TEST_TREE
APPLE_SOURCE_ARCHIVE_SHA256=
FLUTTER_SOURCE_COMMIT=$FOCUSED_TEST_COMMIT
FLUTTER_SOURCE_TREE=$FOCUSED_TEST_TREE
FLUTTER_SOURCE_ARCHIVE_SHA256=
ANDROID_OWNER_SOURCE_COMMIT=$FOCUSED_TEST_COMMIT
ANDROID_OWNER_SOURCE_TREE=$FOCUSED_TEST_TREE
ANDROID_OWNER_SOURCE_ARCHIVE_SHA256=
FLUTTER_PEER_SOURCE_COMMIT=$FOCUSED_TEST_COMMIT
FLUTTER_PEER_SOURCE_TREE=$FOCUSED_TEST_TREE
FLUTTER_PEER_SOURCE_ARCHIVE_SHA256=
if [ "$FLUTTER_APP_REPLAY" -eq 1 ]; then
    [ "$FLUTTER_REPLAY_INPUT_SOURCE" = "$FLUTTER_PEER_SOURCE_COMMIT" ] \
        || fail 'replay input-provider source changed after contract admission'
fi

if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ] || [ "$FLUTTER_APP_REPLAY" -eq 1 ]; then
    [ "$(git_closed -C "$REPO_ROOT" rev-parse --verify "${FLUTTER_APP_ENGINE_COMMIT}^{commit}")" = "$FLUTTER_APP_ENGINE_COMMIT" ] \
        && git_closed -C "$REPO_ROOT" merge-base --is-ancestor "$FLUTTER_APP_ENGINE_COMMIT" refs/remotes/origin/master \
        || fail 'Linux Flutter engine producer is absent from pushed master history'
    engine_tree="$(git_closed -C "$REPO_ROOT" rev-parse "${FLUTTER_APP_ENGINE_COMMIT}^{tree}")"
    engine_patch="$(git_closed -C "$REPO_ROOT" cat-file blob "$FLUTTER_APP_ENGINE_COMMIT:res/flutter/linux-accessibility-retirement.patch" | /usr/bin/sha256sum | /usr/bin/awk '{print $1}')"
    FLUTTER_APP_ENGINE_ROOT="$FLUTTER_ENGINE_STATE_ROOT/$FLUTTER_APP_ENGINE_COMMIT/linux-x86_64-engine"
    for engine_parent in "$FLUTTER_ENGINE_STATE_ROOT" "$FLUTTER_ENGINE_STATE_ROOT/$FLUTTER_APP_ENGINE_COMMIT"; do
        [ -d "$engine_parent" ] && [ ! -L "$engine_parent" ] \
            && [ "$(/usr/bin/readlink -f -- "$engine_parent")" = "$engine_parent" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$engine_parent")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'Linux Flutter engine parent authority differs'
    done
    FLUTTER_APP_ENGINE_ID="$(/usr/bin/stat -c '%d:%i' -- "$FLUTTER_APP_ENGINE_ROOT")"
    exec {FLUTTER_APP_ENGINE_FD}<"$FLUTTER_APP_ENGINE_ROOT" || fail 'cannot retain selected engine capsule'
    [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$FLUTTER_APP_ENGINE_FD")" = "$FLUTTER_APP_ENGINE_ID" ] \
        || fail 'selected engine descriptor identity differs'
    FLUTTER_APP_ENGINE_INVENTORY="$(linux_flutter_engine_inventory)" || fail 'selected engine inventory differs'
    verify_sha256 "$FLUTTER_APP_ENGINE_ROOT/flutter-linux-engine.tar" "$FLUTTER_APP_ENGINE_ARCHIVE_SHA256"
    [ "$(<"$FLUTTER_APP_ENGINE_ROOT/flutter-linux-engine.tar.sha256")" = "$FLUTTER_APP_ENGINE_ARCHIVE_SHA256  flutter-linux-engine.tar" ] \
        || fail 'selected engine checksum differs'
    /usr/bin/tar -xOf "$FLUTTER_APP_ENGINE_ROOT/flutter-linux-engine.tar" engine-manifest.json \
        | /usr/bin/head -c 1048577 > "$RUN/app-engine-manifest.json" \
        || fail 'cannot read the bounded selected engine manifest'
    [ "$(/usr/bin/stat -c '%s' -- "$RUN/app-engine-manifest.json")" -le 1048576 ] \
        || fail 'selected engine manifest exceeds its bound'
    verify_sha256 "$RUN/app-engine-manifest.json" "$FLUTTER_APP_ENGINE_MANIFEST_SHA256"
    FLUTTER_APP_ENGINE_CONTEXT="$(/usr/bin/jq -ceS \
        --arg commit "$FLUTTER_APP_ENGINE_COMMIT" --arg tree "$engine_tree" \
        --arg framework "$FLUTTER_PRESENTATION_CANDIDATE_FRAMEWORK_REVISION" --arg patch "$engine_patch" \
        --arg sdk "$SHA256_FLUTTER_PRESENTATION_CANDIDATE" \
        --arg archive "$FLUTTER_APP_ENGINE_ARCHIVE_SHA256" --arg manifest "$FLUTTER_APP_ENGINE_MANIFEST_SHA256" '
        def role: type == "object" and keys == ["bytes", "sha256"]
            and (.bytes | type == "number" and . == floor and . > 0 and . <= 536870912)
            and (.sha256 | type == "string" and test("^[0-9a-f]{64}$"));
        select(.format == "rustdesk-flutter-linux-engine-artifact-v2" and .profile == "linux-x64-release-toolkit"
            and .source_commit == $commit and .source_tree == $tree and .framework_revision == $framework
            and .patch_sha256 == $patch and .bootstrap_sdk_archive_sha256 == $sdk
            and (.files["libflutter_linux_gtk.so"] | role) and (.files["icudtl.dat"] | role)) |
        {source_commit:$commit, source_tree:$tree, framework_revision:$framework, patch_sha256:$patch,
         archive_sha256:$archive, manifest_sha256:$manifest,
         core:.files["libflutter_linux_gtk.so"], icu:.files["icudtl.dat"]}' "$RUN/app-engine-manifest.json")" \
        || fail 'selected engine manifest does not match independent source, patch, SDK and artifact authority'
    [ "$(linux_flutter_engine_inventory)" = "$FLUTTER_APP_ENGINE_INVENTORY" ] \
        || fail 'selected engine changed during context admission'
    app_context_commit=$FLUTTER_PEER_SOURCE_COMMIT
    app_context_tree=$FLUTTER_PEER_SOURCE_TREE
    if [ "$FLUTTER_APP_REPLAY" -eq 1 ]; then
        [ "$(git_closed -C "$REPO_ROOT" rev-parse --verify "${FLUTTER_APP_COMMIT}^{commit}")" = "$FLUTTER_APP_COMMIT" ] \
            && git_closed -C "$REPO_ROOT" merge-base --is-ancestor "$FLUTTER_APP_COMMIT" refs/remotes/origin/master \
            || fail 'Linux Flutter app commit is absent from pushed master history'
        FLUTTER_APP_TREE="$(git_closed -C "$REPO_ROOT" rev-parse "${FLUTTER_APP_COMMIT}^{tree}")"
        app_context_commit=$FLUTTER_APP_COMMIT
        app_context_tree=$FLUTTER_APP_TREE
        FLUTTER_APP_INPUT_PARENT="$FLUTTER_APP_STATE_ROOT/$FLUTTER_APP_COMMIT"
        FLUTTER_APP_INPUT_ROOT="$FLUTTER_APP_INPUT_PARENT/linux-x86_64-flutter-app"
        for app_parent in "$FLUTTER_APP_STATE_ROOT" "$FLUTTER_APP_INPUT_PARENT"; do
            [ -d "$app_parent" ] && [ ! -L "$app_parent" ] \
                && [ "$(/usr/bin/readlink -f -- "$app_parent")" = "$app_parent" ] \
                && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$app_parent")" = "$HOST_UID:$HOST_GID:700" ] \
                || fail 'Linux Flutter app input parent authority differs'
        done
        [ -d "$FLUTTER_APP_INPUT_ROOT" ] && [ ! -L "$FLUTTER_APP_INPUT_ROOT" ] \
            && [ "$(/usr/bin/readlink -f -- "$FLUTTER_APP_INPUT_ROOT")" = "$FLUTTER_APP_INPUT_ROOT" ] \
            || fail 'Linux Flutter app capsule is absent or ambiguous'
        FLUTTER_APP_INPUT_ID="$(/usr/bin/stat -c '%d:%i' -- "$FLUTTER_APP_INPUT_PARENT")"
        exec {FLUTTER_APP_INPUT_FD}<"$FLUTTER_APP_INPUT_PARENT" || fail 'cannot retain Linux app input parent'
        [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$FLUTTER_APP_INPUT_FD")" = "$FLUTTER_APP_INPUT_ID" ] \
            || fail 'Linux app retained parent identity differs'
        FLUTTER_APP_INPUT_INVENTORY="$(linux_flutter_app_inventory)" || fail 'Linux app input inventory is unsafe'
        [ "$(/usr/bin/sha256sum "$FLUTTER_APP_INPUT_ROOT/app-manifest.json" | /usr/bin/awk '{print $1}')" = "$FLUTTER_APP_EXPECTED_MANIFEST_SHA256" ] \
            || fail 'Linux app manifest differs from the independent requested digest'
    fi
    FLUTTER_APP_RECIPE_SHA256="$(git_closed -C "$REPO_ROOT" cat-file blob "$app_context_commit:scripts/smoke-flutter-peer-presentation-stage.sh" | /usr/bin/sha256sum | /usr/bin/awk '{print $1}')"
    if [ "$FLUTTER_APP_REPLAY" -eq 1 ]; then
        producer_pins=$VM_TRANSIENT/app-producer-pins.env
        git_closed -C "$REPO_ROOT" cat-file blob "$app_context_commit:scripts/pins.env" \
            > "$producer_pins" || fail 'cannot read the exact app producer pins'
        /usr/bin/chmod 0400 -- "$producer_pins"
        FLUTTER_APP_BUILD_CONTEXT="$(/usr/bin/python3 -I -S - \
            "$producer_pins" "$app_context_commit" "$app_context_tree" \
            "$FLUTTER_APP_RECIPE_SHA256" "$FLUTTER_APP_ENGINE_CONTEXT" <<'PY'
import json
import re
import sys

with open(sys.argv[1], 'rb') as source:
    raw = source.read(1024 * 1024 + 1)
if len(raw) > 1024 * 1024:
    raise SystemExit('app producer pins exceed their bound')
pins = raw.decode('utf-8', errors='strict')

def pin(key):
    values = re.findall(r'^' + re.escape(key) + r'="([^"\n]+)"(?:[ \t]+#[^\n]*)?$', pins, re.M)
    if len(values) != 1:
        raise SystemExit('app producer pin is missing or duplicated: ' + key)
    return values[0]

roles = {
    'rust_archive': 'SHA256_RUST_1_75',
    'flutter_archive': 'SHA256_FLUTTER_PRESENTATION_CANDIDATE',
    'flutter_tools_lock': 'SHA256_FLUTTER_PRESENTATION_CANDIDATE_TOOLS_LOCK',
    'flutter_project_lock': 'SHA256_FLUTTER_PRESENTATION_CANDIDATE_PROJECT_LOCK',
    'llvm_archive': 'SHA256_LLVM_15_0_6',
    'frb_codegen': 'SHA256_FLUTTER_PEER_FRB_CODEGEN',
    'vendor_closure': 'SHA256_CARGO_VENDOR_CLOSURE_V1',
    'vendor_config': 'SHA256_CARGO_VENDOR_CONFIG',
    'vcpkg_closure': 'SHA256_FLUTTER_PEER_VCPKG_X64_LINUX_CLOSURE_V1',
    'pub_cache_closure': 'SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE',
}
context = {
    'source_commit': sys.argv[2], 'source_tree': sys.argv[3],
    'builder_config': pin('DEB_BUILDER_CONFIG_ID'),
    'build_recipe_sha256': sys.argv[4],
    'rust_toolchain': pin('RUST_VERSION') + '.0-x86_64-unknown-linux-gnu',
    'flutter_version': pin('FLUTTER_PRESENTATION_CANDIDATE_VERSION'),
    'source_date_epoch': pin('SOURCE_DATE_EPOCH_PIN'),
    'engine': json.loads(sys.argv[5]),
    'inputs': {role: pin(key) for role, key in roles.items()},
}
print(json.dumps(context, sort_keys=True, separators=(',', ':')))
PY
)" || fail 'cannot derive the app context from its exact producer commit'
    else
    FLUTTER_APP_BUILD_CONTEXT="$(printf '{"source_commit":"%s","source_tree":"%s","builder_config":"%s","build_recipe_sha256":"%s","rust_toolchain":"%s.0-x86_64-unknown-linux-gnu","flutter_version":"%s","source_date_epoch":"%s","engine":%s,"inputs":{"rust_archive":"%s","flutter_archive":"%s","flutter_tools_lock":"%s","flutter_project_lock":"%s","llvm_archive":"%s","frb_codegen":"%s","vendor_closure":"%s","vendor_config":"%s","vcpkg_closure":"%s","pub_cache_closure":"%s"}}' \
        "$app_context_commit" "$app_context_tree" "$DEB_BUILDER_CONFIG_ID" \
        "$FLUTTER_APP_RECIPE_SHA256" "$RUST_VERSION" "$FLUTTER_PEER_FLUTTER_VERSION" "$SOURCE_DATE_EPOCH_PIN" "$FLUTTER_APP_ENGINE_CONTEXT" \
        "$SHA256_RUST_1_75" "$FLUTTER_PEER_FLUTTER_SHA256" "$SHA256_FLUTTER_PRESENTATION_CANDIDATE_TOOLS_LOCK" \
        "$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PROJECT_LOCK" "$SHA256_LLVM_15_0_6" "$SHA256_FLUTTER_PEER_FRB_CODEGEN" \
        "$SHA256_CARGO_VENDOR_CLOSURE_V1" "$SHA256_CARGO_VENDOR_CONFIG" \
        "$SHA256_FLUTTER_PEER_VCPKG_X64_LINUX_CLOSURE_V1" "$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE")"
    fi
    [[ "$FLUTTER_APP_BUILD_CONTEXT" != *"'"* ]] && [[ "$FLUTTER_APP_BUILD_CONTEXT" != *$'\n'* ]] \
        || fail 'Linux Flutter app build context is not one shell-inert argument'
fi
DART_SOURCE_COMMIT=
DART_SOURCE_TREE=
DART_SOURCE_ARCHIVE_SHA256=
if [ "$MODE" = dart-audit ]; then
    [ "$(git_closed -C "$REPO_ROOT" symbolic-ref --quiet HEAD)" = refs/heads/master ] \
        || fail 'focused Dart audit requires the one checked-out master authority'
    DART_SOURCE_COMMIT="$(git_closed -C "$REPO_ROOT" rev-parse --verify 'HEAD^{commit}')" \
        || fail 'cannot resolve focused Dart-audit source commit'
    DART_SOURCE_TREE="$(git_closed -C "$REPO_ROOT" rev-parse --verify 'HEAD^{tree}')" \
        || fail 'cannot resolve focused Dart-audit source tree'
    [ "$DART_SOURCE_COMMIT" = \
      "$(git_closed -C "$REPO_ROOT" rev-parse --verify refs/heads/master)" ] \
        && [ "$DART_SOURCE_COMMIT" = \
             "$(git_closed -C "$REPO_ROOT" rev-parse --verify refs/remotes/origin/master)" ] \
        || fail 'focused Dart-audit source differs from pushed master'
    [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'focused Dart audit requires a clean source tree'
    [ -z "$(git_closed -C "$REPO_ROOT" for-each-ref --format='%(refname)' refs/replace)" ] \
        || fail 'Git replacement refs are forbidden'
fi

RUST_AUDIT_SOURCE_COMMIT=
RUST_AUDIT_SOURCE_TREE=
RUST_AUDIT_SOURCE_ARCHIVE_SHA256=
if [ "$MODE" = rust-audit ]; then
    [ "$(git_closed -C "$REPO_ROOT" symbolic-ref --quiet HEAD)" = refs/heads/master ] \
        || fail 'focused Rust audit requires the one checked-out master authority'
    RUST_AUDIT_SOURCE_COMMIT="$(git_closed -C "$REPO_ROOT" rev-parse --verify 'HEAD^{commit}')" \
        || fail 'cannot resolve focused Rust-audit source commit'
    RUST_AUDIT_SOURCE_TREE="$(git_closed -C "$REPO_ROOT" rev-parse --verify 'HEAD^{tree}')" \
        || fail 'cannot resolve focused Rust-audit source tree'
    [ "$RUST_AUDIT_SOURCE_COMMIT" = \
      "$(git_closed -C "$REPO_ROOT" rev-parse --verify refs/heads/master)" ] \
        && [ "$RUST_AUDIT_SOURCE_COMMIT" = \
             "$(git_closed -C "$REPO_ROOT" rev-parse --verify refs/remotes/origin/master)" ] \
        || fail 'focused Rust-audit source differs from pushed master'
    [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'focused Rust audit requires a clean source tree'
    [ -z "$(git_closed -C "$REPO_ROOT" for-each-ref --format='%(refname)' refs/replace)" ] \
        || fail 'Git replacement refs are forbidden'
fi

LIFECYCLE_ARTIFACT_ID=
DEV_CHECK_ARCHIVE_ID=
if [ "$MODE" = flutter-peer-presentation ]; then
    for required_directory in \
        "$ONLINE_INPUTS/vcpkg/installed/x64-linux" \
        "$ONLINE_INPUTS/xvfb-debs" \
        "$ONLINE_INPUTS/atspi-debs"; do
        [ -d "$required_directory" ] && [ ! -L "$required_directory" ] \
            || fail "focused Flutter-peer input directory is absent or ambiguous: $required_directory"
    done
fi
if [ "$MODE" = debian-systemd-lifecycle ]; then
    case "$LIFECYCLE_ARTIFACT:$DEV_CHECK_ARCHIVE" in
        /*:/*) ;;
        *) fail 'lifecycle artifact and devcheck archive paths must be absolute' ;;
    esac
    for lifecycle_input in "$LIFECYCLE_ARTIFACT" "$DEV_CHECK_ARCHIVE"; do
        [ -f "$lifecycle_input" ] && [ ! -L "$lifecycle_input" ] \
            || fail "lifecycle input is absent or ambiguous: $lifecycle_input"
        [ "$(/usr/bin/readlink -f -- "$lifecycle_input" 2>/dev/null)" = \
          "$lifecycle_input" ] \
            || fail "lifecycle input path is not canonical: $lifecycle_input"
    done
    [[ "$LIFECYCLE_ARTIFACT_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'lifecycle artifact SHA-256 is malformed'
    [[ "$LIFECYCLE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'lifecycle source commit is malformed'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$LIFECYCLE_ARTIFACT")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        || fail 'lifecycle artifact is not current-user/current-group mode 0400 with one link'
    [ "$(/usr/bin/sha256sum "$LIFECYCLE_ARTIFACT" | /usr/bin/awk '{ print $1 }')" = \
      "$LIFECYCLE_ARTIFACT_SHA256" ] \
        || fail 'lifecycle artifact digest differs'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$DEV_CHECK_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'devcheck archive metadata differs'
    verify_sha256 "$DEV_CHECK_ARCHIVE" "$SHA256_DEV_CHECK_IMAGE_ARCHIVE"
    [ "$(/usr/bin/dpkg-deb -f "$LIFECYCLE_ARTIFACT" Package 2>/dev/null)" = rustdesk ] \
        || fail 'lifecycle artifact package identity differs'
    [ "$(/usr/bin/dpkg-deb -f "$LIFECYCLE_ARTIFACT" Architecture 2>/dev/null)" = amd64 ] \
        || fail 'lifecycle artifact architecture differs'
    current_commit="$(git_closed -C "$REPO_ROOT" rev-parse --verify 'HEAD^{commit}' 2>/dev/null)" \
        || fail 'cannot resolve lifecycle source commit'
    [ "$current_commit" = "$LIFECYCLE_COMMIT" ] \
        || fail 'lifecycle source does not equal the artifact commit'
    if git_closed -C "$REPO_ROOT" symbolic-ref --quiet HEAD >/dev/null 2>&1; then
        fail 'lifecycle source must be one detached release snapshot'
    fi
    [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all 2>/dev/null)" ] \
        || fail 'lifecycle source snapshot is dirty'
    [ -z "$(git_closed -C "$REPO_ROOT" clean -nffdx 2>/dev/null)" ] \
        || fail 'lifecycle source snapshot retains generated state'
    [ "$(/usr/bin/sha256sum "$DEV_CHECK_DOCKERFILE_SOURCE" | /usr/bin/awk '{ print $1 }')" = \
      "$SHA256_DEV_CHECK_DOCKERFILE" ] \
        || fail 'current devcheck Dockerfile differs from its reviewed pin'
    [[ "$DEV_CHECK_DEBIAN_SNAPSHOT" =~ ^[0-9]{8}T[0-9]{6}Z$ ]] \
        && [[ "$DEV_CHECK_SECURITY_SNAPSHOT" =~ ^[0-9]{8}T[0-9]{6}Z$ ]] \
        && [[ "$DEV_CHECK_SOURCE_DATE_EPOCH" =~ ^[1-9][0-9]*$ ]] \
        || fail 'devcheck reproducible-acquisition pins are malformed'
    /usr/bin/python3 -I -S "$DEBIAN_PACKAGE_AUTHORITY_SOURCE" \
        --repo "$REPO_ROOT" --deb "$LIFECYCLE_ARTIFACT" \
        || fail 'lifecycle artifact failed independent package verification'
    LIFECYCLE_ARTIFACT_ID="$(/usr/bin/stat -c '%d:%i:%s:%u:%g:%a:%h' -- "$LIFECYCLE_ARTIFACT")"
    DEV_CHECK_ARCHIVE_ID="$(/usr/bin/stat -c '%d:%i:%s:%u:%g:%a:%h' -- "$DEV_CHECK_ARCHIVE")"
fi

if [ "$MODE" = android-emulator-runtime ]; then
    [[ "$ANDROID_RUNTIME_ARTIFACT_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Android runtime artifact source commit is malformed'
    [[ "$ANDROID_RUNTIME_APK_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android runtime APK digest is malformed'
    [[ "$ANDROID_TEST_APK_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android runtime instrumentation APK digest is malformed'
    [ "$(git_closed -C "$REPO_ROOT" rev-parse --verify \
        "${ANDROID_RUNTIME_ARTIFACT_COMMIT}^{commit}" 2>/dev/null)" = \
      "$ANDROID_RUNTIME_ARTIFACT_COMMIT" ] \
        || fail 'Android runtime artifact source commit is absent'
    git_closed -C "$REPO_ROOT" merge-base --is-ancestor \
        "$ANDROID_RUNTIME_ARTIFACT_COMMIT" refs/remotes/origin/master \
        || fail 'Android runtime artifact source commit is not on pushed master history'
    ANDROID_RUNTIME_ARTIFACT_TREE="$(git_closed -C "$REPO_ROOT" rev-parse --verify \
        "${ANDROID_RUNTIME_ARTIFACT_COMMIT}^{tree}")" \
        || fail 'cannot resolve Android runtime artifact source tree'
    [[ "$ANDROID_RUNTIME_ARTIFACT_TREE" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Android runtime artifact source tree is malformed'
    [ -d "$ANDROID_ARTIFACT_STATE_ROOT" ] \
        && [ ! -L "$ANDROID_ARTIFACT_STATE_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$ANDROID_ARTIFACT_STATE_ROOT")" = \
             "$ANDROID_ARTIFACT_STATE_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ANDROID_ARTIFACT_STATE_ROOT")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'Android runtime artifact state root metadata differs'
    ANDROID_ARTIFACT_INPUT_ROOT="$ANDROID_ARTIFACT_STATE_ROOT/$ANDROID_RUNTIME_ARTIFACT_COMMIT"
    [ -d "$ANDROID_ARTIFACT_INPUT_ROOT" ] \
        && [ ! -L "$ANDROID_ARTIFACT_INPUT_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$ANDROID_ARTIFACT_INPUT_ROOT")" = \
             "$ANDROID_ARTIFACT_INPUT_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ANDROID_ARTIFACT_INPUT_ROOT")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/find "$ANDROID_ARTIFACT_INPUT_ROOT" \
            -mindepth 1 -maxdepth 1 -printf '%f\n')" = \
             "$ANDROID_ARTIFACT_DESTINATION" ] \
        || fail 'commit-bound Android runtime artifact root differs'
    artifact_destination="$ANDROID_ARTIFACT_INPUT_ROOT/$ANDROID_ARTIFACT_DESTINATION"
    artifact_apk="$artifact_destination/rustdesk-x86_64-runtime-test.apk"
    artifact_checksum="$artifact_apk.sha256"
    artifact_test_apk="$artifact_destination/rustdesk-x86_64-instrumentation-test.apk"
    artifact_test_checksum="$artifact_test_apk.sha256"
    [ -d "$artifact_destination" ] && [ ! -L "$artifact_destination" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$artifact_destination")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/find "$artifact_destination" -mindepth 1 -maxdepth 1 \
            -printf '%f\n' | LC_ALL=C /usr/bin/sort)" = \
             $'rustdesk-x86_64-instrumentation-test.apk\nrustdesk-x86_64-instrumentation-test.apk.sha256\nrustdesk-x86_64-runtime-test.apk\nrustdesk-x86_64-runtime-test.apk.sha256' ] \
        || fail 'Android runtime artifact destination inventory differs'
    for artifact_file in "$artifact_apk" "$artifact_checksum" \
        "$artifact_test_apk" "$artifact_test_checksum"; do
        [ -f "$artifact_file" ] && [ ! -L "$artifact_file" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$artifact_file")" = \
                 "$HOST_UID:$HOST_GID:400:1" ] \
            || fail "Android runtime artifact file metadata differs: $artifact_file"
    done
    [ "$(<"$artifact_checksum")" = \
      "$ANDROID_RUNTIME_APK_SHA256  rustdesk-x86_64-runtime-test.apk" ] \
        && [ "$(/usr/bin/sha256sum "$artifact_apk" | /usr/bin/awk '{ print $1 }')" = \
             "$ANDROID_RUNTIME_APK_SHA256" ] \
        || fail 'Android runtime artifact digest differs'
    [ "$(<"$artifact_test_checksum")" = \
      "$ANDROID_TEST_APK_SHA256  rustdesk-x86_64-instrumentation-test.apk" ] \
        || fail 'Android runtime instrumentation checksum differs'
    [ "$(/usr/bin/sha256sum "$artifact_test_apk" | /usr/bin/awk '{ print $1 }')" = \
      "$ANDROID_TEST_APK_SHA256" ] \
        || fail 'Android runtime instrumentation APK digest differs'
    [ -z "$(/usr/bin/findmnt -rn -o TARGET --submounts \
        "$ANDROID_ARTIFACT_INPUT_ROOT")" ] \
        || fail 'Android runtime artifact root contains a descendant mount'
    ANDROID_ARTIFACT_INPUT_ID="$(/usr/bin/stat -c '%d:%i' -- \
        "$ANDROID_ARTIFACT_INPUT_ROOT")"
    ANDROID_ARTIFACT_INPUT_INVENTORY="$(android_runtime_artifact_inventory)" \
        || fail 'cannot inventory the commit-bound Android runtime artifact'
    exec {ANDROID_ARTIFACT_INPUT_FD}<"$ANDROID_ARTIFACT_INPUT_ROOT" \
        || fail 'cannot retain the commit-bound Android runtime artifact root'
    [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ANDROID_ARTIFACT_INPUT_FD")" = \
      "$ANDROID_ARTIFACT_INPUT_ID" ] \
        || fail 'retained Android runtime artifact root identity differs'
fi

if [ "$MODE" = linux-service-receiver-tests ] \
   || { [ "$MODE" = android-emulator-runtime ] \
        && { [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] \
             || [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ] \
             || [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; }; }; then
    [[ "$ANDROID_RUNTIME_PEER_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        && [[ "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android peer artifact identity is malformed'
    [ "$(git_closed -C "$REPO_ROOT" rev-parse --verify "${ANDROID_RUNTIME_PEER_COMMIT}^{commit}")" = \
      "$ANDROID_RUNTIME_PEER_COMMIT" ] \
        && git_closed -C "$REPO_ROOT" merge-base --is-ancestor \
            "$ANDROID_RUNTIME_PEER_COMMIT" refs/remotes/origin/master \
        || fail 'Android peer artifact source is not on pushed master history'
    ANDROID_RUNTIME_PEER_TREE="$(git_closed -C "$REPO_ROOT" rev-parse --verify "${ANDROID_RUNTIME_PEER_COMMIT}^{tree}")" \
        || fail 'cannot resolve the Android peer artifact source tree'
    peer_state="$ANDROID_PEER_STATE_ROOT"
    peer_parent="$peer_state/$ANDROID_RUNTIME_PEER_COMMIT"
    ANDROID_PEER_SHARE_ROOT=$peer_parent
    ANDROID_PEER_INPUT_ROOT="$peer_parent/linux-x86_64-peer"
    for parent in "$peer_state" "$peer_parent"; do
        [ -d "$parent" ] && [ ! -L "$parent" ] \
            && [ "$(/usr/bin/readlink -f -- "$parent")" = "$parent" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$parent")" = "$HOST_UID:$HOST_GID:700" ] \
            || fail 'Android peer artifact parent authority differs'
    done
    [ "$(/usr/bin/find "$peer_parent" -mindepth 1 -maxdepth 1 -printf '%f\n')" = linux-x86_64-peer ] \
        || fail 'Android peer share inventory differs'
    ANDROID_PEER_SHARE_ID=$(/usr/bin/stat -c '%d:%i' -- "$peer_parent")
    [ -d "$ANDROID_PEER_INPUT_ROOT" ] && [ ! -L "$ANDROID_PEER_INPUT_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$ANDROID_PEER_INPUT_ROOT")" = "$ANDROID_PEER_INPUT_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ANDROID_PEER_INPUT_ROOT")" = "$HOST_UID:$HOST_GID:500" ] \
        && [ -z "$(/usr/bin/findmnt -rn -o TARGET --submounts "$ANDROID_PEER_INPUT_ROOT")" ] \
        || fail 'Android peer capsule authority differs'
    ANDROID_PEER_INPUT_ID=$(/usr/bin/stat -c '%d:%i' -- "$ANDROID_PEER_INPUT_ROOT")
    ANDROID_PEER_INPUT_INVENTORY="$(android_peer_runtime_inventory)" \
        || fail 'cannot inventory the Android peer capsule'
    [ "$(/usr/bin/sha256sum "$ANDROID_PEER_INPUT_ROOT/peer-manifest.json" | /usr/bin/awk '{print $1}')" = \
      "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" ] \
        || fail 'Android peer manifest digest differs'
    exec {ANDROID_PEER_INPUT_FD}<"$ANDROID_PEER_INPUT_ROOT" \
        || fail 'cannot retain the Android peer capsule'
    [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ANDROID_PEER_INPUT_FD")" = "$ANDROID_PEER_INPUT_ID" ] \
        || fail 'retained Android peer capsule identity differs'
fi
linux_receiver_inputs_before=
installed_settings_inputs_before=
if [ "$FLUTTER_INSTALLED_SETTINGS" -ne 0 ]; then
    installed_settings_inputs_before="$(installed_settings_input_inventory)" \
        || fail 'cannot capture installed settings inputs'
fi
if [ "$MODE" = linux-service-receiver-tests ]; then
    linux_receiver_inputs_before="$(linux_receiver_input_inventory)" \
        || fail 'cannot capture installed Linux receiver inputs'
fi

readonly OVERLAY=$VM_TRANSIENT/overlay.qcow2
readonly PAYLOAD=$VM_TRANSIENT/payload.iso
readonly SEED=$VM_TRANSIENT/seed.iso
readonly SERIAL_SOCKET=$RUN/serial.sock
SERIAL_LOG=$RUN/serial.log
readonly SERIAL_ARCHIVE=$RUN_ROOT/$MODE-console-${RUN##*/}.serial.log
readonly CAPTURE_RECEIPT=$RUN/capture.receipt
readonly OUTPUT_SOCKET=$RUN/output.sock
readonly OUTPUT_LOG=$RUN/output.log
readonly OUTPUT_ARCHIVE=$RUN_ROOT/$MODE-${RUN##*/}.serial.log
readonly OUTPUT_CAPTURE_RECEIPT=$RUN/output-capture.receipt
readonly QMP_SOCKET=$RUN/qmp.sock
readonly QEMU_PIDFILE=$RUN/qemu.pid
readonly LISTENERS_BEFORE=$RUN/listeners.before
readonly LISTENERS_DURING=$RUN/listeners.during
readonly LISTENERS_AFTER=$RUN/listeners.after
readonly NEW_DURING=$RUN/listeners.new-during
readonly NEW_AFTER=$RUN/listeners.new-after
LISTENER_OBSERVATION_NUMBER=0
readonly RUST_TEST_SOURCE_ARCHIVE=$VM_TRANSIENT/source.tar
readonly FUSE_BEFORE_SOURCE=$VM_TRANSIENT/fuse-before.rs
readonly APPLE_SOURCE_ARCHIVE=$VM_TRANSIENT/apple-source.tar
readonly FLUTTER_SOURCE_ARCHIVE=$VM_TRANSIENT/flutter-source.tar
readonly ANDROID_OWNER_SOURCE_ARCHIVE=$VM_TRANSIENT/android-owner-source.tar
readonly ANDROID_EMULATOR_SOURCE_ARCHIVE=$VM_TRANSIENT/android-emulator-source.tar
readonly FLUTTER_PEER_SOURCE_ARCHIVE=$VM_TRANSIENT/flutter-peer-source.tar
readonly DART_SOURCE_ARCHIVE=$VM_TRANSIENT/dart-source.tar
readonly RUST_AUDIT_SOURCE_ARCHIVE=$VM_TRANSIENT/rust-audit-source.tar
readonly VIRTIOFS_SOCKET=$RUN/vfs-input.sock
readonly VIRTIOFSD_LOG=$RUN/virtiofsd-input.log
readonly FLUTTER_CANDIDATE_VIRTIOFS_SOCKET=$RUN/vfs-flutter-candidate.sock
readonly FLUTTER_CANDIDATE_VIRTIOFSD_LOG=$RUN/virtiofsd-flutter-candidate.log
readonly FLUTTER_FAILURE_ROOT=$RUN/flutter-peer-failure
readonly FLUTTER_FAILURE_VIRTIOFS_SOCKET=$RUN/vfs-flutter-failure.sock
readonly FLUTTER_FAILURE_VIRTIOFSD_LOG=$RUN/virtiofsd-flutter-failure.log
readonly ANDROID_FAILURE_ROOT=$RUN/android-runtime-failure
readonly ANDROID_FAILURE_VIRTIOFS_SOCKET=$RUN/vfs-android-failure.sock
readonly ANDROID_FAILURE_VIRTIOFSD_LOG=$RUN/virtiofsd-android-failure.log
readonly ARTIFACT_VIRTIOFS_SOCKET=$RUN/vfs-artifact.sock
readonly ARTIFACT_VIRTIOFSD_LOG=$RUN/virtiofsd-artifact.log
readonly ARTIFACT_INPUT_VIRTIOFS_SOCKET=$RUN/vfs-artifact-input.sock
readonly ARTIFACT_INPUT_VIRTIOFSD_LOG=$RUN/virtiofsd-artifact-input.log

if [ "$MODE" = flutter-peer-presentation ] && [ "$FLUTTER_APP_BUILD_ONLY" -eq 0 ]; then
    /usr/bin/install -d -m 0700 -- "$FLUTTER_FAILURE_ROOT"
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$FLUTTER_FAILURE_ROOT")" = \
      "$HOST_UID:$HOST_GID:700" ] \
        && [ -z "$(/usr/bin/find "$FLUTTER_FAILURE_ROOT" -mindepth 1 -print -quit)" ] \
        || fail 'Flutter peer failure-output authority metadata differs'
fi

if [ "$MODE" = android-emulator-runtime ] || [ "$MODE" = android-runtime-log-tests ]; then
    /usr/bin/install -d -m 0700 -- "$ANDROID_FAILURE_ROOT"
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ANDROID_FAILURE_ROOT")" = "$HOST_UID:$HOST_GID:700" ] \
        && [ -z "$(/usr/bin/find "$ANDROID_FAILURE_ROOT" -mindepth 1 -print -quit)" ] \
        || fail 'Android runtime failure-output authority differs'
fi

if [ "$MODE" = android-emulator-app ] || [ "$MODE" = android-peer-build ] \
   || [ "$MODE" = linux-flutter-engine-build ] \
   || [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
    if [ -e "$ARTIFACT_PUBLICATION_STATE_ROOT" ] \
       || [ -L "$ARTIFACT_PUBLICATION_STATE_ROOT" ]; then
        [ -d "$ARTIFACT_PUBLICATION_STATE_ROOT" ] \
            && [ ! -L "$ARTIFACT_PUBLICATION_STATE_ROOT" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ARTIFACT_PUBLICATION_STATE_ROOT")" = \
                 "$HOST_UID:$HOST_GID:700" ] \
            || fail 'artifact state root metadata differs'
    else
        /usr/bin/install -d -m 0700 -- "$ARTIFACT_PUBLICATION_STATE_ROOT"
    fi
    ARTIFACT_STATE_ROOT_ID="$(/usr/bin/stat -c '%d:%i' -- "$ARTIFACT_PUBLICATION_STATE_ROOT")"
    [ -z "$(/usr/bin/findmnt -rn -o TARGET --submounts "$ARTIFACT_PUBLICATION_STATE_ROOT")" ] \
        || fail 'artifact state root contains a descendant mount'
    vm_artifact_cache_admit "$ARTIFACT_PUBLICATION_STATE_ROOT" "$ARTIFACT_STATE_ROOT_ID" \
        || fail 'retained build cache admission failed before artifact creation'
    # Creating the directory decides which of two builds of one commit owns it.
    /usr/bin/mkdir -m 0700 -- "$VM_RESULT_ROOT" \
        || fail "commit-bound artifact output already exists: $VM_RESULT_ROOT"
    # Cleanup owns the output only from here on, never another run's artifact.
    ARTIFACT_OUTPUT_PARENT_ID="$(/usr/bin/stat -c '%d:%i' -- "$VM_RESULT_ROOT")"
    ARTIFACT_OUTPUT_PARENT=$VM_RESULT_ROOT
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ARTIFACT_OUTPUT_PARENT")" = \
      "$HOST_UID:$HOST_GID:700" ] \
        && [ -z "$(/usr/bin/find "$ARTIFACT_OUTPUT_PARENT" -mindepth 1 -print -quit)" ] \
        || fail 'commit-bound artifact output metadata differs'
    exec {ARTIFACT_OUTPUT_FD}<"$ARTIFACT_OUTPUT_PARENT" \
        || fail 'cannot retain the commit-bound artifact output'
    [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ARTIFACT_OUTPUT_FD")" = \
      "$ARTIFACT_OUTPUT_PARENT_ID" ] \
        || fail 'retained artifact output identity differs'
fi

linux_flutter_sources_before="$(/usr/bin/sha256sum "$LINUX_FLUTTER_ARTIFACT_SOURCE" "$LINUX_FLUTTER_ARTIFACT_TEST")"
base_before="$(/usr/bin/sha512sum "$BASE")"
docker_before="$(/usr/bin/sha256sum "$DOCKER_BUNDLE")"
git_package_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$GIT_PACKAGE"):$(/usr/bin/sha256sum "$GIT_PACKAGE")"
boot_root_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$BOOT_ROOT")"
kernel_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$KERNEL"):$(/usr/bin/sha256sum "$KERNEL")"
initrd_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$INITRD"):$(/usr/bin/sha256sum "$INITRD")"
sources_before="$(/usr/bin/sha256sum "$OUTER_SOURCE" "$GUEST_SCRIPT" "$ENTRY_PREFLIGHT" "$VERIFY_SCRIPT" "$VERIFY_RELEASE_SOURCE" "$RELEASE_PARENT_SOURCE" "$RELEASE_PUBLISHER_SOURCE" "$RELEASE_FINALIZER_SOURCE" "$RELEASE_WORKSPACE_RUNTIME_TEST" "$RUN_ADMISSION_TEST" "$ANDROID_PEER_ARTIFACT_SOURCE" "$ANDROID_PEER_ARTIFACT_TEST" "$ANDROID_RUNTIME_PROGRESS_TEST" "$FORK_VERSION_SOURCE" "$APPLE_CHECK_SOURCE" "$FLUTTER_PEER_SOURCE" "$FLUTTER_TOOLS_FINALIZER_SOURCE" "$VERIFY_SCAN_SOURCE" "$FRB_CODEGEN_SOURCE" "$DART_VERIFY_SOURCE" "$SMOKE_SERVER_SOURCE" "${AUTHORITY_GATE_SOURCES[@]}" "$RUST_AUDIT_SOURCE" "$RUST_AUDIT_POLICY_SOURCE" "$RUST_AUDIT_CHECKER" "$RUST_AUDIT_DOCKERFILE_SOURCE" "$ANDROID_KEYSTORE_SOURCE" "$ANDROID_KEYSTORE_INNER" "$ANDROID_KEYSTORE_CHECKER" "$ANDROID_BUILDER_SOURCE" "$ANDROID_APK_BUILD_SOURCE" "$ANDROID_BUILDER_CHECKER" "$ANDROID_GRADLE_SOURCE" "$ANDROID_GRADLE_CHECKER" "$ANDROID_BUILDER_IMAGE_CHECKER" "$DEB_BUILDER_IMAGE_CHECKER" "$DEBIAN_BUILDER_SOURCE" "$DEBIAN_BUILDER_AUTHORITY_CHECKER" "$SYSTEMD_RUNTIME_LIBS_SOURCE" "$SYSTEMD_LIFECYCLE_GUEST_SOURCE" "$SYSTEMD_LOGINCTL_SOURCE" "$DEBIAN_PACKAGE_AUTHORITY_SOURCE" "$SYSTEMD_UNIT_SOURCE" "$DEV_CHECK_DOCKERFILE_SOURCE" "$WIN_HELPER_IMAGE_CHECKER" "$WINDOWS_HELPER_AUTHORITY_CHECKER" "$WINDOWS_HELPER_RUNTIME_TEST" "$ANDROID_BUILDER_DOCKERFILE" "$DEB_BUILDER_DOCKERFILE" "$WIN_HELPER_DOCKERFILE" "$BUILDER_BOOTSTRAP_SEAL_DOCKERFILE" "$ANDROID_BUILDER_CERTIFICATION_DOCKERFILE" "$DEB_BUILDER_CERTIFICATION_DOCKERFILE" "$WIN_HELPER_CERTIFICATION_DOCKERFILE" "$WINDOWS_HELPER_RUNTIME_SOURCE" "$WINDOWS_HELPER_EXTRACTOR" "$WINDOWS_GOLDEN_INSPECTOR" "$WINDOWS_BUILD_SOURCE" "$WINDOWS_PROVISION_SOURCE" "$WINDOWS_GOLDEN_SOURCE" "$ANDROID_RUST_SOURCE" "$ANDROID_EMULATOR_BOOT_SOURCE" "$ANDROID_EMULATOR_APP_SOURCE" "$ANDROID_EMULATOR_RUNTIME_SOURCE" "$ANDROID_RECENTS_DRIVER_SOURCE" "$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES" "$ANDROID_EMULATOR_APK_VERIFIER" "$ANDROID_APK_MANIFEST_VERIFIER" "$ARTIFACT_RESULT_PUBLISHER_SOURCE" "$OFFLINE_IMAGE_PROVENANCE_SOURCE" "$ONLINE_FETCH_SOURCE" "$ONLINE_FETCH_VM_SOURCE" "$ONLINE_FETCH_VM_GUEST_SOURCE" "$ONLINE_FETCH_ENTRY_PREFLIGHT" "$ONLINE_FETCH_AUTHORITY_CHECKER" "$ONLINE_FETCH_RENAME_CHECKER" "$ONLINE_PUB_CACHE_OUTPUT_SOURCE" "$ONLINE_GRADLE_OUTPUT_SOURCE" "$ONLINE_GRADLE_OUTPUT_AUTHORITY_CHECKER" "$ANDROID_GRADLE_CACHE_PROJECTOR" "$ANDROID_GRADLE_WRAPPER_PROPERTIES" "$DART_AUDIT_SOURCE" "$DART_AUDIT_RESULT_SOURCE" "$DART_AUDIT_CHECKER" "$REQUIREMENTS_SOURCE" "$HARDENING_SOURCE" "$BOOT_DERIVER" "$CAPTURE_HELPER" "$CLEANUP_HELPER" "$VM_STORAGE_SOURCE" "$SCRIPT_DIR/vm-transient-storage.sh" "$VIRTIOFSD_LAUNCHER" "$LIB_SOURCE" "$PIN_SOURCE")"
focused_inputs_before=
if [[ "$MODE" = linux-service-uid-tests || "$MODE" = linux-systemd-notification-tests || "$MODE" = linux-ipc-parent-tests ]]; then
    focused_inputs_before="$(linux_service_uid_input_inventory)" \
        || fail 'cannot inventory sealed Linux UID-policy inputs'
elif [ "$MODE" = hbb-common-fs ] || [ "$MODE" = cpace-recovery-tests ] \
   || [ "$MODE" = linux-pa-authority-tests ]; then
    focused_inputs_before="$(
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS" "$CARGO_VENDOR_ROOT"
        if [ "$HBB_LOGIND_NATIVE" -eq 1 ]; then
            /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
                "$CARGO_VENDOR_CONFIG" "$DEV_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
            /usr/bin/sha256sum -- \
                "$CARGO_VENDOR_CONFIG" "$DEV_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
        elif [ "$MODE" = linux-pa-authority-tests ]; then
            /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
                "$CARGO_VENDOR_CONFIG" "$DEV_CHECK_IMAGE_ARCHIVE" \
                "$PA_RUNTIME_CANDIDATE" "$VIRTIOFSD_PACKAGE"
            /usr/bin/sha256sum -- \
                "$CARGO_VENDOR_CONFIG" "$DEV_CHECK_IMAGE_ARCHIVE" \
                "$PA_RUNTIME_CANDIDATE" "$VIRTIOFSD_PACKAGE"
        else
            /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
                "$RUST_TEST_ARCHIVE" "$CARGO_VENDOR_CONFIG" "$DEB_BUILDER_ARCHIVE" \
                "$VIRTIOFSD_PACKAGE"
            /usr/bin/sha256sum -- "$RUST_TEST_ARCHIVE" "$CARGO_VENDOR_CONFIG" \
                "$DEB_BUILDER_ARCHIVE" "$VIRTIOFSD_PACKAGE"
        fi
    )"
elif [ "$MODE" = apple-conform ]; then
    focused_inputs_before="$(
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS" "$CARGO_VENDOR_ROOT"
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
            "$CARGO_VENDOR_CONFIG" "$APPLE_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
        /usr/bin/sha256sum -- \
            "$CARGO_VENDOR_CONFIG" "$APPLE_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
    )"
elif [ "$MODE" = android-rust-lifecycle-tests ]; then
    focused_inputs_before="$(
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- \
            "${rust_lifecycle_dirs[@]}"
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
            "${rust_lifecycle_files[@]}"
        /usr/bin/sha256sum -- "${rust_lifecycle_files[@]}"
        if [[ "$RUST_TEST_PROFILE" = whiteboard-display-lifetime || "$RUST_TEST_PROFILE" = whiteboard-helper-lifetime || "$RUST_TEST_PROFILE" = input-revocation || "$RUST_TEST_PROFILE" = input-release || "$RUST_TEST_PROFILE" = input-lifetime || "$RUST_TEST_PROFILE" = clipboard || "$RUST_TEST_PROFILE" = video-vpx ]]; then
            engine_xvfb_input_inventory
        fi
    )"
elif [ "$MODE" = android-rust-target-check ]; then
    focused_inputs_before="$(android_rust_target_input_inventory)" \
        || fail 'cannot inventory the sealed Android Rust target-check inputs'
elif [ "$MODE" = flutter-peer-presentation ]; then
    focused_inputs_before="$(flutter_peer_input_inventory)" \
        || fail 'cannot inventory the sealed Flutter full-peer inputs'
elif [ "$MODE" = flutter-model-tests ]; then
    focused_inputs_before="$(flutter_model_input_inventory)" \
        || fail 'cannot inventory sealed focused Flutter inputs'
elif [ "$MODE" = android-owner-tests ]; then
    focused_inputs_before="$(android_owner_input_inventory)" \
        || fail 'cannot inventory the sealed Android owner-state inputs'
elif [ "$MODE" = android-peer-build ] || [ "$MODE" = cm-file-replay ]; then
    if [ "$MODE" = cm-file-replay ]; then
        focused_inputs_before="$(cm_pa_input_inventory)" \
            || fail 'cannot inventory CM PulseAudio product-pair inputs'
    else
        focused_inputs_before="$(android_peer_input_inventory)" \
        || fail 'cannot inventory sealed Android peer inputs'
    fi
elif [ "$MODE" = android-emulator-runtime ]; then
    focused_inputs_before="$(android_emulator_runtime_input_inventory)" \
        || fail 'cannot inventory the sealed Android runtime inputs'
elif [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ]; then
    focused_inputs_before="$(android_emulator_input_inventory)" \
        || fail 'cannot inventory the sealed Android emulator inputs'
elif [ "$MODE" = dart-audit ]; then
    focused_inputs_before="$(
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS"
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$DART_AUDIT_IMAGE_ARCHIVE"
        /usr/bin/sha256sum -- "$DART_AUDIT_IMAGE_ARCHIVE"
    )"
elif [ "$MODE" = rust-audit ]; then
    focused_inputs_before="$(
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS" "$CARGO_VENDOR_ROOT"
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
            "$CARGO_VENDOR_CONFIG" "$RUST_AUDIT_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
        /usr/bin/sha256sum -- \
            "$CARGO_VENDOR_CONFIG" "$RUST_AUDIT_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
    )"
fi
capture_listeners >"$LISTENERS_BEFORE"
report_listener_delta before ''
LISTENER_BASELINE_RECORDED=1
vm_source_command /usr/bin/qemu-img create -q -f qcow2 -F qcow2 -b "$BASE" "$OVERLAY" "$OVERLAY_SIZE"
[ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$OVERLAY")" = "$HOST_UID:$HOST_GID:600:1" ] \
    || fail 'pass-private overlay metadata differs'

if [ "$MODE" = android-runtime-log-tests ]; then
    [ -f "$VIRTIOFSD_PACKAGE" ] && [ ! -L "$VIRTIOFSD_PACKAGE" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$VIRTIOFSD_PACKAGE")" = \
             "$HOST_UID:$HOST_GID:400:1:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE" ] \
        || fail 'runtime-log output exporter package authority differs'
    verify_sha256 "$VIRTIOFSD_PACKAGE" "$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    verify_sha512 "$VIRTIOFSD_PACKAGE" "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    runtime_failure_package_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$VIRTIOFSD_PACKAGE"):$(/usr/bin/sha256sum "$VIRTIOFSD_PACKAGE")"
    /usr/bin/install -d -m 0700 -- "$RUN/virtiofsd-package"
    /usr/bin/dpkg-deb --extract "$VIRTIOFSD_PACKAGE" "$RUN/virtiofsd-package" \
        || fail 'cannot extract the authenticated runtime-log output exporter'
    VIRTIOFSD_BINARY="$RUN/virtiofsd-package/usr/libexec/virtiofsd"
    [ -f "$VIRTIOFSD_BINARY" ] && [ ! -L "$VIRTIOFSD_BINARY" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%h:%s' -- "$VIRTIOFSD_BINARY")" = \
             "$HOST_UID:$HOST_GID:1:$SIZE_VERIFIER_VM_VIRTIOFSD_BINARY" ] \
        || fail 'runtime-log output exporter binary authority differs'
    /usr/bin/chmod 0500 "$VIRTIOFSD_BINARY"
    verify_sha256 "$VIRTIOFSD_BINARY" "$SHA256_VERIFIER_VM_VIRTIOFSD_BINARY"
elif [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
    /usr/bin/install -d -m 0700 -- "$RUN/virtiofsd-package"
    /usr/bin/dpkg-deb --extract "$VIRTIOFSD_PACKAGE" "$RUN/virtiofsd-package" \
        || fail 'cannot extract the authenticated engine-input exporter privately'
    VIRTIOFSD_BINARY="$RUN/virtiofsd-package/usr/libexec/virtiofsd"
    [ -f "$VIRTIOFSD_BINARY" ] && [ ! -L "$VIRTIOFSD_BINARY" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%h:%s' -- "$VIRTIOFSD_BINARY")" = \
             "$HOST_UID:$HOST_GID:1:$SIZE_VERIFIER_VM_VIRTIOFSD_BINARY" ] \
        || fail 'engine-input exporter metadata differs'
    /usr/bin/chmod 0500 "$VIRTIOFSD_BINARY"
    verify_sha256 "$VIRTIOFSD_BINARY" "$SHA256_VERIFIER_VM_VIRTIOFSD_BINARY"
elif [ "$MODE" = hbb-common-fs ] || [ "$MODE" = cpace-recovery-tests ] \
   || [ "$MODE" = linux-pa-authority-tests ] \
   || [ "$MODE" = linux-service-uid-tests ] \
   || [ "$MODE" = linux-systemd-notification-tests ] || [ "$MODE" = linux-ipc-parent-tests ] \
   || [ "$MODE" = android-rust-lifecycle-tests ] \
   || [ "$MODE" = android-rust-target-check ]; then
    vm_source_command git_closed -C "$REPO_ROOT" archive --format=tar "$RUST_TEST_SOURCE_COMMIT" \
        >"$RUST_TEST_SOURCE_ARCHIVE" \
        || fail 'cannot create the exact focused Rust-workload source archive'
    /usr/bin/chmod 0400 "$RUST_TEST_SOURCE_ARCHIVE"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$RUST_TEST_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        || fail 'focused Rust-workload source archive metadata differs'
    RUST_TEST_SOURCE_ARCHIVE_SHA256="$(
        /usr/bin/sha256sum "$RUST_TEST_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }'
    )"
    if [ "$HBB_FUSE_READ_TESTS" -eq 1 ]; then
        git_closed -C "$REPO_ROOT" merge-base --is-ancestor \
            70104b58483ab48d14ea337f662650b87c31d8f7 "$RUST_TEST_SOURCE_COMMIT" \
            || fail 'FUSE comparison source is not on the reviewed source history'
        vm_source_command git_closed -C "$REPO_ROOT" show \
            70104b58483ab48d14ea337f662650b87c31d8f7:libs/clipboard/src/platform/unix/fuse/cs.rs \
            >"$FUSE_BEFORE_SOURCE" || fail 'cannot stage exact earlier FUSE source'
        /usr/bin/chmod 0400 "$FUSE_BEFORE_SOURCE"
        verify_sha256 "$FUSE_BEFORE_SOURCE" 3c7fad9d747cec3489ca6d4f09f41a81c59d1ae66d72b20c9f122d1c7cff6154
    fi
    /usr/bin/install -d -m 0700 -- "$RUN/virtiofsd-package"
    /usr/bin/dpkg-deb --extract "$VIRTIOFSD_PACKAGE" "$RUN/virtiofsd-package" \
        || fail 'cannot extract the authenticated virtiofsd package privately'
    VIRTIOFSD_BINARY="$RUN/virtiofsd-package/usr/libexec/virtiofsd"
    [ -f "$VIRTIOFSD_BINARY" ] && [ ! -L "$VIRTIOFSD_BINARY" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%h:%s' -- "$VIRTIOFSD_BINARY")" = \
             "$HOST_UID:$HOST_GID:1:$SIZE_VERIFIER_VM_VIRTIOFSD_BINARY" ] \
        || fail 'extracted virtiofsd binary is absent or ambiguous'
    /usr/bin/chmod 0500 "$VIRTIOFSD_BINARY"
    verify_sha256 "$VIRTIOFSD_BINARY" "$SHA256_VERIFIER_VM_VIRTIOFSD_BINARY"
elif [ "$MODE" = apple-conform ]; then
    vm_source_command git_closed -C "$REPO_ROOT" archive --format=tar "$APPLE_SOURCE_COMMIT" \
        >"$APPLE_SOURCE_ARCHIVE" \
        || fail 'cannot create the exact Apple-conformance source archive'
    /usr/bin/chmod 0400 "$APPLE_SOURCE_ARCHIVE"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$APPLE_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        || fail 'Apple-conformance source archive metadata differs'
    APPLE_SOURCE_ARCHIVE_SHA256="$(
        /usr/bin/sha256sum "$APPLE_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }'
    )"
    /usr/bin/install -d -m 0700 -- "$RUN/virtiofsd-package"
    /usr/bin/dpkg-deb --extract "$VIRTIOFSD_PACKAGE" "$RUN/virtiofsd-package" \
        || fail 'cannot extract the authenticated virtiofsd package privately'
    VIRTIOFSD_BINARY="$RUN/virtiofsd-package/usr/libexec/virtiofsd"
    [ -f "$VIRTIOFSD_BINARY" ] && [ ! -L "$VIRTIOFSD_BINARY" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%h:%s' -- "$VIRTIOFSD_BINARY")" = \
             "$HOST_UID:$HOST_GID:1:$SIZE_VERIFIER_VM_VIRTIOFSD_BINARY" ] \
        || fail 'extracted virtiofsd binary is absent or ambiguous'
    /usr/bin/chmod 0500 "$VIRTIOFSD_BINARY"
    verify_sha256 "$VIRTIOFSD_BINARY" "$SHA256_VERIFIER_VM_VIRTIOFSD_BINARY"
elif [ "$MODE" = flutter-model-tests ]; then
    vm_source_command git_closed -C "$REPO_ROOT" archive --format=tar "$FLUTTER_SOURCE_COMMIT" \
        >"$FLUTTER_SOURCE_ARCHIVE" \
        || fail 'cannot create the exact focused Flutter-test source archive'
    /usr/bin/chmod 0400 "$FLUTTER_SOURCE_ARCHIVE"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$FLUTTER_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        || fail 'focused Flutter-test source archive metadata differs'
    FLUTTER_SOURCE_ARCHIVE_SHA256="$(
        /usr/bin/sha256sum "$FLUTTER_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }'
    )"
    /usr/bin/install -d -m 0700 -- "$RUN/virtiofsd-package"
    /usr/bin/dpkg-deb --extract "$VIRTIOFSD_PACKAGE" "$RUN/virtiofsd-package" \
        || fail 'cannot extract the authenticated virtiofsd package privately'
    VIRTIOFSD_BINARY="$RUN/virtiofsd-package/usr/libexec/virtiofsd"
    [ -f "$VIRTIOFSD_BINARY" ] && [ ! -L "$VIRTIOFSD_BINARY" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%h:%s' -- "$VIRTIOFSD_BINARY")" = \
             "$HOST_UID:$HOST_GID:1:$SIZE_VERIFIER_VM_VIRTIOFSD_BINARY" ] \
        || fail 'extracted virtiofsd binary is absent or ambiguous'
    /usr/bin/chmod 0500 "$VIRTIOFSD_BINARY"
    verify_sha256 "$VIRTIOFSD_BINARY" "$SHA256_VERIFIER_VM_VIRTIOFSD_BINARY"
elif [ "$MODE" = android-owner-tests ]; then
    vm_source_command git_closed -C "$REPO_ROOT" archive --format=tar "$ANDROID_OWNER_SOURCE_COMMIT" \
        >"$ANDROID_OWNER_SOURCE_ARCHIVE" \
        || fail 'cannot create the exact focused Android owner-state source archive'
    /usr/bin/chmod 0400 "$ANDROID_OWNER_SOURCE_ARCHIVE"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$ANDROID_OWNER_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        || fail 'focused Android owner-state source archive metadata differs'
    ANDROID_OWNER_SOURCE_ARCHIVE_SHA256="$(
        /usr/bin/sha256sum "$ANDROID_OWNER_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }'
    )"
    /usr/bin/install -d -m 0700 -- "$RUN/virtiofsd-package"
    /usr/bin/dpkg-deb --extract "$VIRTIOFSD_PACKAGE" "$RUN/virtiofsd-package" \
        || fail 'cannot extract the authenticated virtiofsd package privately'
    VIRTIOFSD_BINARY="$RUN/virtiofsd-package/usr/libexec/virtiofsd"
    [ -f "$VIRTIOFSD_BINARY" ] && [ ! -L "$VIRTIOFSD_BINARY" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%h:%s' -- "$VIRTIOFSD_BINARY")" = \
             "$HOST_UID:$HOST_GID:1:$SIZE_VERIFIER_VM_VIRTIOFSD_BINARY" ] \
        || fail 'extracted virtiofsd binary is absent or ambiguous'
    /usr/bin/chmod 0500 "$VIRTIOFSD_BINARY"
    verify_sha256 "$VIRTIOFSD_BINARY" "$SHA256_VERIFIER_VM_VIRTIOFSD_BINARY"
elif [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ] \
   || [ "$MODE" = android-emulator-runtime ] || [ "$MODE" = android-peer-build ] \
   || [ "$MODE" = cm-file-replay ]; then
    vm_source_command git_closed -C "$REPO_ROOT" archive --format=tar "$ANDROID_EMULATOR_SOURCE_COMMIT" \
        >"$ANDROID_EMULATOR_SOURCE_ARCHIVE" \
        || fail 'cannot create the exact Android emulator harness source archive'
    /usr/bin/chmod 0400 "$ANDROID_EMULATOR_SOURCE_ARCHIVE"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$ANDROID_EMULATOR_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        || fail 'Android emulator harness source archive metadata differs'
    ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256="$(
        /usr/bin/sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }'
    )"
    /usr/bin/install -d -m 0700 -- "$RUN/virtiofsd-package"
    /usr/bin/dpkg-deb --extract "$VIRTIOFSD_PACKAGE" "$RUN/virtiofsd-package" \
        || fail 'cannot extract the authenticated virtiofsd package privately'
    VIRTIOFSD_BINARY="$RUN/virtiofsd-package/usr/libexec/virtiofsd"
    [ -f "$VIRTIOFSD_BINARY" ] && [ ! -L "$VIRTIOFSD_BINARY" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%h:%s' -- "$VIRTIOFSD_BINARY")" = \
             "$HOST_UID:$HOST_GID:1:$SIZE_VERIFIER_VM_VIRTIOFSD_BINARY" ] \
        || fail 'extracted virtiofsd binary is absent or ambiguous'
    /usr/bin/chmod 0500 "$VIRTIOFSD_BINARY"
    verify_sha256 "$VIRTIOFSD_BINARY" "$SHA256_VERIFIER_VM_VIRTIOFSD_BINARY"
elif [ "$MODE" = flutter-peer-presentation ]; then
    vm_source_command git_closed -C "$REPO_ROOT" archive --format=tar "$FLUTTER_PEER_SOURCE_COMMIT" \
        >"$FLUTTER_PEER_SOURCE_ARCHIVE" \
        || fail 'cannot create the exact focused Flutter-peer source archive'
    /usr/bin/chmod 0400 "$FLUTTER_PEER_SOURCE_ARCHIVE"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$FLUTTER_PEER_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        || fail 'focused Flutter-peer source archive metadata differs'
    FLUTTER_PEER_SOURCE_ARCHIVE_SHA256="$(
        /usr/bin/sha256sum "$FLUTTER_PEER_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }'
    )"
    /usr/bin/install -d -m 0700 -- "$RUN/virtiofsd-package"
    /usr/bin/dpkg-deb --extract "$VIRTIOFSD_PACKAGE" "$RUN/virtiofsd-package" \
        || fail 'cannot extract the authenticated virtiofsd package privately'
    VIRTIOFSD_BINARY="$RUN/virtiofsd-package/usr/libexec/virtiofsd"
    [ -f "$VIRTIOFSD_BINARY" ] && [ ! -L "$VIRTIOFSD_BINARY" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%h:%s' -- "$VIRTIOFSD_BINARY")" = \
             "$HOST_UID:$HOST_GID:1:$SIZE_VERIFIER_VM_VIRTIOFSD_BINARY" ] \
        || fail 'extracted virtiofsd binary is absent or ambiguous'
    /usr/bin/chmod 0500 "$VIRTIOFSD_BINARY"
    verify_sha256 "$VIRTIOFSD_BINARY" "$SHA256_VERIFIER_VM_VIRTIOFSD_BINARY"
elif [ "$MODE" = dart-audit ]; then
    vm_source_command git_closed -C "$REPO_ROOT" archive --format=tar "$DART_SOURCE_COMMIT" \
        >"$DART_SOURCE_ARCHIVE" \
        || fail 'cannot create the exact focused Dart-audit source archive'
    /usr/bin/chmod 0400 "$DART_SOURCE_ARCHIVE"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$DART_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        || fail 'focused Dart-audit source archive metadata differs'
    DART_SOURCE_ARCHIVE_SHA256="$(
        /usr/bin/sha256sum "$DART_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }'
    )"
elif [ "$MODE" = rust-audit ]; then
    vm_source_command git_closed -C "$REPO_ROOT" archive --format=tar "$RUST_AUDIT_SOURCE_COMMIT" \
        >"$RUST_AUDIT_SOURCE_ARCHIVE" \
        || fail 'cannot create the exact focused Rust-audit source archive'
    /usr/bin/chmod 0400 "$RUST_AUDIT_SOURCE_ARCHIVE"
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$RUST_AUDIT_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        || fail 'focused Rust-audit source archive metadata differs'
    RUST_AUDIT_SOURCE_ARCHIVE_SHA256="$(
        /usr/bin/sha256sum "$RUST_AUDIT_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }'
    )"
    /usr/bin/install -d -m 0700 -- "$RUN/virtiofsd-package"
    /usr/bin/dpkg-deb --extract "$VIRTIOFSD_PACKAGE" "$RUN/virtiofsd-package" \
        || fail 'cannot extract the authenticated virtiofsd package privately'
    VIRTIOFSD_BINARY="$RUN/virtiofsd-package/usr/libexec/virtiofsd"
    [ -f "$VIRTIOFSD_BINARY" ] && [ ! -L "$VIRTIOFSD_BINARY" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%h:%s' -- "$VIRTIOFSD_BINARY")" = \
             "$HOST_UID:$HOST_GID:1:$SIZE_VERIFIER_VM_VIRTIOFSD_BINARY" ] \
        || fail 'extracted virtiofsd binary is absent or ambiguous'
    /usr/bin/chmod 0500 "$VIRTIOFSD_BINARY"
    verify_sha256 "$VIRTIOFSD_BINARY" "$SHA256_VERIFIER_VM_VIRTIOFSD_BINARY"
fi

payload_identity=()
lifecycle_payload_grafts=()
if [ "$MODE" = network-impairment-probe ]; then
    lifecycle_payload_grafts=(
        "repo/scripts/test-network-impairment-native.py=$SCRIPT_DIR/test-network-impairment-native.py"
        "repo/scripts/flutter-peer-netem.py=$SCRIPT_DIR/flutter-peer-netem.py"
    )
elif [ "$MODE" = authority-smoke ]; then
    for source in "${AUTHORITY_GATE_SOURCES[@]}"; do
        lifecycle_payload_grafts+=("repo/${source#"$REPO_ROOT/"}=$source")
    done
elif [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
    payload_identity=(-uid 1000 -gid 1000)
    lifecycle_payload_grafts=(
        "devcheck.docker.tar.gz=$DEV_CHECK_IMAGE_ARCHIVE"
        "repo/scripts/prepare-flutter-linux-engine.py=$ENGINE_PREPARE_SOURCE"
        "repo/res/flutter/linux-accessibility-retirement.patch=$ENGINE_RETIREMENT_PATCH"
        "repo/scripts/test-flutter-linux-accessible-retirement.cc=$ENGINE_RETIREMENT_TEST"
        "repo/scripts/test-flutter-linux-settings.cc=$ENGINE_SETTINGS_TEST"
        "repo/scripts/test-flutter-linux-compositor.cc=$ENGINE_COMPOSITOR_TEST"
        "xvfb-debs=$ONLINE_INPUTS/xvfb-debs"
        "repo/scripts/smoke-xvfb-prepare.sh=$SCRIPT_DIR/smoke-xvfb-prepare.sh"
        "repo/scripts/smoke-xvfb-packages.tsv=$SCRIPT_DIR/smoke-xvfb-packages.tsv"
        "repo/scripts/smoke-xvfb-files.tsv=$SCRIPT_DIR/smoke-xvfb-files.tsv"
    )
elif [ "$MODE" = debian-systemd-lifecycle ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=(
        "devcheck.docker.tar.gz=$DEV_CHECK_ARCHIVE"
        "artifact/rustdesk-x86_64.deb=$LIFECYCLE_ARTIFACT"
    )
elif [ "$MODE" = hbb-common-fs ] || [ "$MODE" = cpace-recovery-tests ] \
   || [ "$MODE" = linux-pa-authority-tests ] \
   || [ "$MODE" = linux-service-uid-tests ] \
   || [ "$MODE" = linux-systemd-notification-tests ] || [ "$MODE" = linux-ipc-parent-tests ] \
   || [ "$MODE" = android-rust-lifecycle-tests ] \
   || [ "$MODE" = android-rust-target-check ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("source.tar=$RUST_TEST_SOURCE_ARCHIVE")
    if [ "$HBB_FUSE_READ_TESTS" -eq 1 ]; then
        lifecycle_payload_grafts+=("fuse-before.rs=$FUSE_BEFORE_SOURCE")
    fi
    if [ "$MODE" = linux-pa-authority-tests ]; then
        lifecycle_payload_grafts+=("pa-runtime-candidate.tar.gz=$PA_RUNTIME_CANDIDATE")
    fi
elif [ "$MODE" = apple-conform ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("source.tar=$APPLE_SOURCE_ARCHIVE")
elif [ "$MODE" = flutter-model-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("source.tar=$FLUTTER_SOURCE_ARCHIVE")
elif [ "$MODE" = android-owner-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("source.tar=$ANDROID_OWNER_SOURCE_ARCHIVE")
elif [ "$MODE" = debian-maintainer-tests ]; then
    payload_identity=(-uid 0 -gid 0)
    for source in "${debian_maintainer_sources[@]}"; do
        lifecycle_payload_grafts+=("repo/${source#"$REPO_ROOT/"}=$source")
    done
    debian_prerm_baseline=$VM_TRANSIENT/debian-prerm-before
    (set -o noclobber; git_closed -C "$REPO_ROOT" show \
        a5d3fb539999e11bb2a15543fbc70366c1a3df41:res/DEBIAN/prerm >"$debian_prerm_baseline") \
        || fail 'cannot export the exact Debian prerm baseline'
    [ "$(/usr/bin/sha256sum "$debian_prerm_baseline" | /usr/bin/awk '{print $1}')" = \
        89a2f108215ea75de2cc61624fd37d46e7f05abf904475e62f56ddf6acd137a9 ] \
        || fail 'Debian prerm baseline digest differs'
    /usr/bin/chmod 400 "$debian_prerm_baseline"
    lifecycle_payload_grafts+=("repo/res/DEBIAN/prerm-before=$debian_prerm_baseline")
    # The package scripts and the unit of 1.4.7-hardened.6, the last release that stopped the service for an update.
    for script in preinst postinst prerm postrm unit; do
        released_path=res/DEBIAN/$script
        [ "$script" != unit ] || released_path=res/rustdesk.service
        (set -o noclobber; git_closed -C "$REPO_ROOT" show \
            "57bcb529e0fa7477bb8a5ed542e013dfbb7bb56f:$released_path" >"$VM_TRANSIENT/debian-released-$script") \
            || fail 'cannot export the released Debian scripts'
        /usr/bin/chmod 400 "$VM_TRANSIENT/debian-released-$script"
        lifecycle_payload_grafts+=("repo/res/DEBIAN/released-$script=$VM_TRANSIENT/debian-released-$script")
    done
elif [ "$MODE" = libyuv-port-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("deb-builder.docker.tar.gz=$DEB_BUILDER_ARCHIVE"
        "repo/inputs/libyuv.tar.gz=$libyuv_archive")
    for source in "${libyuv_sources[@]}"; do
        lifecycle_payload_grafts+=("repo/${source#"$REPO_ROOT/"}=$source")
    done
elif [ "$MODE" = linux-launcher-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("devcheck.docker.tar.gz=$DEV_CHECK_IMAGE_ARCHIVE")
    for source in "${launcher_sources[@]}"; do
        lifecycle_payload_grafts+=("repo/${source#"$REPO_ROOT/"}=$source")
    done
    launcher_baseline=$VM_TRANSIENT/linux-launcher-before.cc
    (set -o noclobber; git_closed -C "$REPO_ROOT" show \
        53f66299854ff3b962b9a8b1172920c9c648c645:flutter/linux/main.cc >"$launcher_baseline") \
        || fail 'cannot export the Linux launcher baseline'
    verify_sha256 "$launcher_baseline" c05ef73020005d87a3c67603aac39f9075f1a41596115c869979a684b5ccbf28
    /usr/bin/chmod 400 "$launcher_baseline"
    lifecycle_payload_grafts+=("repo/flutter/linux/main-before.cc=$launcher_baseline")
elif { [ "$MODE" = debian-polkit-tests ] || [ "$MODE" = debian-elf-role-tests ] || [ "$MODE" = debian-package-tests ]; }; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("repo/build.py=$DEBIAN_CONTROL_SOURCE")
    if [ "$MODE" = debian-package-tests ]; then
        lifecycle_payload_grafts+=(
            "devcheck.docker.tar.gz=$DEV_CHECK_IMAGE_ARCHIVE"
            "repo/res/com.carriez.RustDesk.policy=$REPO_ROOT/res/com.carriez.RustDesk.policy"
        )
    fi
    if [ "$MODE" = debian-elf-role-tests ]; then
        debian_elf_baseline=$VM_TRANSIENT/debian-elf-role-baseline.py
        (
            set -o noclobber
            git_closed -C "$REPO_ROOT" show \
                f41c04622656869b43cf0742b9ceb79cce81a2e7:scripts/verify-debian-package-authority.py \
                >"$debian_elf_baseline"
        ) || fail 'cannot export the exact historical Debian ELF baseline'
        [ "$(/usr/bin/sha256sum "$debian_elf_baseline" | /usr/bin/awk '{print $1}')" = \
            1da47d4ea90bc8901a92c4cc7ef4bf6a94a7f1b1dc6f1127e7429ca0ea2b49c0 ] \
            || fail 'historical Debian ELF baseline digest differs'
        /usr/bin/chmod 400 "$debian_elf_baseline"
        lifecycle_payload_grafts+=("repo/scripts/debian-elf-role-baseline.py=$debian_elf_baseline")
    fi
elif [ "$MODE" = dependency-inventory ]; then
    payload_identity=(-uid 1000 -gid 1000)
    inventory_git=$VM_TRANSIENT/inventory-git
    git_closed -c init.defaultBranch=master \
        init --quiet --template= --object-format=sha1 "$inventory_git"
    /usr/bin/cp -- "$inventory_index" "$inventory_git/.git/index"
    [ "$(/usr/bin/sha256sum "$inventory_git/.git/index" | /usr/bin/awk '{print $1}')" = "$inventory_index_sha" ] \
        || fail 'dependency inventory index changed while staging'
    lifecycle_payload_grafts=("repo/.git=$inventory_git/.git" "repo/.github/workflows=$REPO_ROOT/.github/workflows")
    for source in "${inventory_sources[@]}"; do
        [ "$source" != .github/workflows/DISABLED.md ] || continue
        lifecycle_payload_grafts+=("repo/$source=$REPO_ROOT/$source")
    done

elif [ "$MODE" = ledger-token-count ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=(
        "ledger-tokenizer-inputs.tar.gz=$LEDGER_TOKENIZER_ARCHIVE"
        "repo/scripts/count-ledger-tokens.py=$LEDGER_TOKEN_COUNT_SOURCE"
        "repo/scripts/test-vm-storage-watch.py=$STORAGE_WATCH_TEST"
    )
elif [ "$MODE" = host-network-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=(
        "repo/scripts/test-vm-host-network.py=$VM_HOST_NETWORK_TEST"
        "repo/scripts/vm-run-sockets.py=$VM_RUN_SOCKETS_SOURCE"
    )
elif [ "$MODE" = linux-service-receiver-tests ]; then
    payload_identity=(-uid 1000 -gid 1000)
    lifecycle_payload_grafts=(
        "devcheck.docker.tar.gz=$DEV_CHECK_IMAGE_ARCHIVE"
        "polkit-runtime-candidate.tar.gz=$PROJECT_STORAGE/online/candidates/polkit-runtime/polkit-runtime-candidate.tar.gz"
        "receiver/rustdesk=$ANDROID_PEER_INPUT_ROOT/rustdesk"
        "receiver/probe_client=$ANDROID_PEER_INPUT_ROOT/probe_client"
        "receiver/smoke_readiness=$ANDROID_PEER_INPUT_ROOT/smoke_readiness"
        "receiver/peer-manifest.json=$ANDROID_PEER_INPUT_ROOT/peer-manifest.json"
        "repo/scripts/test-linux-service-receiver-native.py=$SCRIPT_DIR/test-linux-service-receiver-native.py"
        "repo/scripts/test-linux-logind-session-selection.py=$SCRIPT_DIR/test-linux-logind-session-selection.py"
        "repo/scripts/verify-linux-service-password-ipc.py=$SCRIPT_DIR/verify-linux-service-password-ipc.py"
        "repo/src/ipc.rs=$REPO_ROOT/src/ipc.rs"
        "repo/src/ipc/password.rs=$REPO_ROOT/src/ipc/password.rs"
        "repo/src/ipc/auth.rs=$REPO_ROOT/src/ipc/auth.rs"
        "repo/src/ipc/uid_policy.rs=$REPO_ROOT/src/ipc/uid_policy.rs"
        "repo/src/ipc/fs.rs=$REPO_ROOT/src/ipc/fs.rs"
        "repo/src/core_main.rs=$REPO_ROOT/src/core_main.rs"
        "repo/src/ui_interface.rs=$REPO_ROOT/src/ui_interface.rs"
        "repo/src/flutter_ffi.rs=$REPO_ROOT/src/flutter_ffi.rs"
        "repo/src/common.rs=$REPO_ROOT/src/common.rs"
        "repo/src/platform/linux.rs=$REPO_ROOT/src/platform/linux.rs"
        "repo/src/platform/windows.rs=$REPO_ROOT/src/platform/windows.rs"
        "repo/src/server.rs=$REPO_ROOT/src/server.rs"
        "repo/libs/hbb_common/src/config.rs=$REPO_ROOT/libs/hbb_common/src/config.rs"
        "repo/libs/libxdo-sys-stub/native=$REPO_ROOT/libs/libxdo-sys-stub/native"
        "repo/res/com.carriez.RustDesk.policy=$REPO_ROOT/res/com.carriez.RustDesk.policy"
        "repo/res/service-managers/openrc/rustdesk=$REPO_ROOT/res/service-managers/openrc/rustdesk"
        "xvfb-debs=$ONLINE_INPUTS/xvfb-debs"
        "repo/scripts/smoke-xvfb-prepare.sh=$SCRIPT_DIR/smoke-xvfb-prepare.sh"
        "repo/scripts/smoke-xvfb-packages.tsv=$SCRIPT_DIR/smoke-xvfb-packages.tsv"
        "repo/scripts/smoke-xvfb-files.tsv=$SCRIPT_DIR/smoke-xvfb-files.tsv"
    )
elif [ "$MODE" = pe-canonicalizer-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("repo/scripts/canonicalize-pe.py=$PE_CANONICALIZER_SOURCE")
elif [ "$MODE" = windows-service-result-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=(
        "repo/scripts/verify-windows-installed-service-result.py=$WINDOWS_SERVICE_RESULT_SOURCE"
        "repo/scripts/test-windows-installed-service-hash.py=$WINDOWS_SERVICE_HASH_TEST"
    )
elif [ "$MODE" = fixed-archive-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=(
        "repo/scripts/online-fixed-archive-output.py=$FIXED_ARCHIVE_HELPER"
        "repo/scripts/online-wix-nuget-retire.py=$FIXED_ARCHIVE_WIX_RETIRE"
        "repo/res/vcpkg/libvpx/fixed-archive-acquisition-v1.txt=$FIXED_ARCHIVE_MANIFEST"
        "repo/res/vcpkg/libvpx/windows-tools.sha512=$FIXED_ARCHIVE_WINDOWS_TOOLS"
        "repo/scripts/test-verifier-vm-base-metadata.sh=$BASE_METADATA_TEST"
        "repo/scripts/derive-verifier-vm-boot-assets.sh=$BOOT_DERIVER"
    )
elif [ "$MODE" = android-frame-tests ] || [ "$MODE" = x11-display-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=(
        "devcheck.docker.tar.gz=$DEV_CHECK_IMAGE_ARCHIVE"
        "xvfb-debs=$ONLINE_INPUTS/xvfb-debs"
        "repo/scripts/android-emulator-frame.py=$SCRIPT_DIR/android-emulator-frame.py"
        "repo/scripts/flutter-peer-source-x11.c=$SCRIPT_DIR/flutter-peer-source-x11.c"
        "repo/scripts/x11-frame-oracle.h=$SCRIPT_DIR/x11-frame-oracle.h"
        "repo/scripts/test-x11-frame-oracle.c=$SCRIPT_DIR/test-x11-frame-oracle.c"
        "repo/scripts/flutter-peer-presentation-x11.c=$SCRIPT_DIR/flutter-peer-presentation-x11.c"
        "repo/scripts/flutter-peer-native-components.h=$SCRIPT_DIR/flutter-peer-native-components.h"
        "repo/scripts/flutter-peer-wakelock.h=$SCRIPT_DIR/flutter-peer-wakelock.h"
        "repo/scripts/flutter-peer-recent-search.h=$SCRIPT_DIR/flutter-peer-recent-search.h"
        "repo/scripts/test-android-frame-native.py=$SCRIPT_DIR/test-android-frame-native.py"
        "repo/scripts/build-x11-frame-source.py=$SCRIPT_DIR/build-x11-frame-source.py"
        "repo/scripts/smoke-xvfb-prepare.sh=$SCRIPT_DIR/smoke-xvfb-prepare.sh"
        "repo/scripts/smoke-xvfb-packages.tsv=$SCRIPT_DIR/smoke-xvfb-packages.tsv"
        "repo/scripts/smoke-xvfb-files.tsv=$SCRIPT_DIR/smoke-xvfb-files.tsv"
    )
    if [ "$MODE" = android-frame-tests ]; then
        soak_before=$VM_TRANSIENT/flutter-peer-soak-before.c
        (set -o noclobber; git_closed -C "$REPO_ROOT" show \
            f1b704e177d2eebb3e97409909dae8cdff8039be:scripts/flutter-peer-presentation-x11.c \
            >"$soak_before") || fail 'cannot export the exact historical soak controller'
        [ "$(/usr/bin/sha256sum "$soak_before" | /usr/bin/awk '{print $1}')" = \
          4dac44e4709a163f32afedffd7bde5e2d47ee8bf52c8801ed4048bde3ad3326d ] \
            || fail 'historical soak controller digest differs'
        /usr/bin/chmod 400 "$soak_before"
        lifecycle_payload_grafts+=("repo/scripts/flutter-peer-soak-before.c=$soak_before")
    fi
    if [ "$MODE" = x11-display-tests ]; then
        lifecycle_payload_grafts+=(
            "repo/scripts/test-linux-cursor-image.py=$SCRIPT_DIR/test-linux-cursor-image.py"
            "repo/scripts/test-linux-cursor-image.cc=$SCRIPT_DIR/test-linux-cursor-image.cc"
            "repo/flutter/third_party/flutter_custom_cursor/linux/flutter_custom_cursor_plugin.cc=$REPO_ROOT/flutter/third_party/flutter_custom_cursor/linux/flutter_custom_cursor_plugin.cc"
            "repo/scripts/test-x11-display-native.py=$SCRIPT_DIR/test-x11-display-native.py"
            "repo/scripts/test-x11-display.rs=$SCRIPT_DIR/test-x11-display.rs"
            "repo/scripts/test-x11-monitor-topology.c=$SCRIPT_DIR/test-x11-monitor-topology.c"
            "repo/scripts/test-x11-thread-context.rs=$SCRIPT_DIR/test-x11-thread-context.rs"
            "repo/scripts/fixtures/x11-thread-context-before-retry.rs=$SCRIPT_DIR/fixtures/x11-thread-context-before-retry.rs"
            "repo/scripts/test-x11-enigo-route.rs=$SCRIPT_DIR/test-x11-enigo-route.rs"
            "repo/scripts/test-x11-enigo-cleanup.c=$SCRIPT_DIR/test-x11-enigo-cleanup.c"
            "repo/scripts/test-x11-text-observer.c=$SCRIPT_DIR/test-x11-text-observer.c"
            "repo/scripts/test-xdo-keymap-lifetime.c=$SCRIPT_DIR/test-xdo-keymap-lifetime.c"
            "repo/scripts/test-xdo-mouse-modifiers.c=$SCRIPT_DIR/test-xdo-mouse-modifiers.c"
            "repo/scripts/test-xdo-scratch-key.c=$SCRIPT_DIR/test-xdo-scratch-key.c"
            "repo/scripts/test-xdo-constructor.c=$SCRIPT_DIR/test-xdo-constructor.c"
            "repo/scripts/test-xdo-input-state.c=$SCRIPT_DIR/test-xdo-input-state.c"
            "repo/scripts/verify-debian-package-authority.py=$SCRIPT_DIR/verify-debian-package-authority.py"
            "repo/libs/libxdo-sys-stub/native/build.py=$REPO_ROOT/libs/libxdo-sys-stub/native/build.py"
            "repo/libs/libxdo-sys-stub/native/xdo.c=$REPO_ROOT/libs/libxdo-sys-stub/native/xdo.c"
            "repo/libs/libxdo-sys-stub/native/xdo.h=$REPO_ROOT/libs/libxdo-sys-stub/native/xdo.h"
            "repo/libs/libxdo-sys-stub/native/xdo_version.h=$REPO_ROOT/libs/libxdo-sys-stub/native/xdo_version.h"
            "repo/libs/libxdo-sys-stub/native/COPYRIGHT=$REPO_ROOT/libs/libxdo-sys-stub/native/COPYRIGHT"
            "repo/libs/libxdo-sys-stub/native/SOURCE.txt=$REPO_ROOT/libs/libxdo-sys-stub/native/SOURCE.txt"
            "repo/libs/enigo/src/lib.rs=$REPO_ROOT/libs/enigo/src/lib.rs"
            "repo/libs/enigo/src/keyboard_state.rs=$REPO_ROOT/libs/enigo/src/keyboard_state.rs"
            "repo/libs/enigo/src/linux/xdo.rs=$REPO_ROOT/libs/enigo/src/linux/xdo.rs"
            "repo/test-inputs/log-0.4.22/.cargo-checksum.json=$CARGO_VENDOR_ROOT/log-0.4.22/.cargo-checksum.json"
            "repo/test-inputs/log-0.4.22/src/lib.rs=$CARGO_VENDOR_ROOT/log-0.4.22/src/lib.rs"
            "repo/test-inputs/log-0.4.22/src/macros.rs=$CARGO_VENDOR_ROOT/log-0.4.22/src/macros.rs"
            "repo/test-inputs/log-0.4.22/src/__private_api.rs=$CARGO_VENDOR_ROOT/log-0.4.22/src/__private_api.rs"
            "repo/test-inputs/log-0.4.22/src/serde.rs=$CARGO_VENDOR_ROOT/log-0.4.22/src/serde.rs"
            "repo/scripts/test-x11-window-focus.rs=$SCRIPT_DIR/test-x11-window-focus.rs"
            "repo/scripts/test-x11-window-focus.c=$SCRIPT_DIR/test-x11-window-focus.c"
            "repo/scripts/test-x11-focus-lifecycle.rs=$SCRIPT_DIR/test-x11-focus-lifecycle.rs"
            "repo/scripts/fixtures/x11-window-focus-before-deadline.rs=$SCRIPT_DIR/fixtures/x11-window-focus-before-deadline.rs"
            "repo/scripts/fixtures/x11-focus-auth-before-bounded-file.rs=$SCRIPT_DIR/fixtures/x11-focus-auth-before-bounded-file.rs"
            "repo/src/platform/linux.rs=$REPO_ROOT/src/platform/linux.rs"
            "repo/src/platform/linux/native_context.rs=$REPO_ROOT/src/platform/linux/native_context.rs"
            "repo/src/platform/linux/x11_context.rs=$REPO_ROOT/src/platform/linux/x11_context.rs"
            "repo/src/platform/linux/x11_cursor.rs=$REPO_ROOT/src/platform/linux/x11_cursor.rs"
            "repo/src/platform/mod.rs=$REPO_ROOT/src/platform/mod.rs"
            "repo/src/platform/macos/cursor_snapshot.rs=$REPO_ROOT/src/platform/macos/cursor_snapshot.rs"
            "repo/src/platform/macos.rs=$REPO_ROOT/src/platform/macos.rs"
            "repo/src/server/input_service.rs=$REPO_ROOT/src/server/input_service.rs"
            "repo/libs/hbb_common/src/platform/mod.rs=$REPO_ROOT/libs/hbb_common/src/platform/mod.rs"
            "repo/libs/hbb_common/src/platform/x11_display.rs=$REPO_ROOT/libs/hbb_common/src/platform/x11_display.rs"
            "repo/src/platform/linux/window_focus.rs=$REPO_ROOT/src/platform/linux/window_focus.rs"
            "repo/src/platform/linux/window_focus_deadline.rs=$REPO_ROOT/src/platform/linux/window_focus_deadline.rs"
            "repo/src/platform/linux/window_focus_auth.rs=$REPO_ROOT/src/platform/linux/window_focus_auth.rs"
            "repo/scripts/fixtures/x11-display-iter-before.rs=$SCRIPT_DIR/fixtures/x11-display-iter-before.rs"
            "repo/scripts/fixtures/x11-server-before-local-route.rs=$SCRIPT_DIR/fixtures/x11-server-before-local-route.rs"
            "repo/libs/scrap/src/x11/iter.rs=$REPO_ROOT/libs/scrap/src/x11/iter.rs"
            "repo/libs/scrap/src/x11/ffi.rs=$REPO_ROOT/libs/scrap/src/x11/ffi.rs"
            "repo/libs/scrap/src/x11/server.rs=$REPO_ROOT/libs/scrap/src/x11/server.rs"
            "repo/libs/scrap/src/x11/display.rs=$REPO_ROOT/libs/scrap/src/x11/display.rs"
            "repo/libs/scrap/src/x11/capturer.rs=$REPO_ROOT/libs/scrap/src/x11/capturer.rs"
            "repo/libs/scrap/src/common/x11.rs=$REPO_ROOT/libs/scrap/src/common/x11.rs"
            "repo/libs/scrap/src/common/frame_compare.rs=$REPO_ROOT/libs/scrap/src/common/frame_compare.rs"
        )
        if [ "$X11_CLIPBOARD_ONLY" -eq 0 ]; then
            lifecycle_payload_grafts+=(
                "repo/scripts/test-xdo-loader-native.py=$SCRIPT_DIR/test-xdo-loader-native.py"
                "repo/scripts/stage-debian-systemd-runtime-libs.sh=$SCRIPT_DIR/stage-debian-systemd-runtime-libs.sh"
                "repo/scripts/test-xdo-loader.rs=$SCRIPT_DIR/test-xdo-loader.rs"
                "repo/scripts/test-xdo-enigo.rs=$SCRIPT_DIR/test-xdo-enigo.rs"
                "repo/libs/enigo/src/linux/mod.rs=$REPO_ROOT/libs/enigo/src/linux/mod.rs"
                "repo/libs/enigo/src/linux/nix_impl.rs=$REPO_ROOT/libs/enigo/src/linux/nix_impl.rs"
                "repo/scripts/fixtures/xdo-loader-common.rs=$SCRIPT_DIR/fixtures/xdo-loader-common.rs"
                "repo/scripts/fixtures/xdo-input-exports.txt=$SCRIPT_DIR/fixtures/xdo-input-exports.txt"
                "repo/scripts/fixtures/xdo-retired-apis.txt=$SCRIPT_DIR/fixtures/xdo-retired-apis.txt"
                "repo/scripts/xdo-loader-inputs.txt=$SCRIPT_DIR/xdo-loader-inputs.txt"
                "repo/libs/libxdo-sys-stub/src/lib.rs=$REPO_ROOT/libs/libxdo-sys-stub/src/lib.rs"
                "repo/Cargo.lock=$REPO_ROOT/Cargo.lock"
            )
            while read -r loader_package loader_expected loader_extra; do
                [[ "$loader_package" == \#* ]] && continue
                lifecycle_payload_grafts+=("repo/xdo-vendor/$loader_package=$CARGO_VENDOR_ROOT/$loader_package")
            done <"$SCRIPT_DIR/xdo-loader-inputs.txt"
        fi
    fi
    if [ "$X11_CLIPBOARD_ONLY" -eq 1 ]; then
        lifecycle_payload_grafts+=(
            "repo/scripts/test-native-clipboard-listener.py=$SCRIPT_DIR/test-native-clipboard-listener.py"
            "repo/scripts/test-native-clipboard-listener.rs=$SCRIPT_DIR/test-native-clipboard-listener.rs"
            "repo/scripts/test-native-clipboard-authority-lifetime.rs=$SCRIPT_DIR/test-native-clipboard-authority-lifetime.rs"
            "repo/scripts/fixtures/clipboard-error-before-stop.rs=$SCRIPT_DIR/fixtures/clipboard-error-before-stop.rs"
            "repo/scripts/clipboard-listener-inputs.txt=$SCRIPT_DIR/clipboard-listener-inputs.txt"
            "repo/src/clipboard.rs=$REPO_ROOT/src/clipboard.rs"
            "repo/Cargo.lock=$REPO_ROOT/Cargo.lock"
            "repo/Cargo.toml=$REPO_ROOT/Cargo.toml"
        )
        while read -r package expected extra_field; do
            [[ "$package" == \#* ]] && continue
            lifecycle_payload_grafts+=("repo/clipboard-vendor/$package=$CARGO_VENDOR_ROOT/$package")
        done <"$SCRIPT_DIR/clipboard-listener-inputs.txt"
    fi
elif [ "$MODE" = cm-file-replay ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("source.tar=$ANDROID_EMULATOR_SOURCE_ARCHIVE")
    if [ "$CM_DIRECTORY_DOWNLOAD" -eq 0 ]; then
    lifecycle_payload_grafts+=(
        "pa-runtime-candidate.tar.gz=$PA_RUNTIME_CANDIDATE"
        "xvfb-debs=$ONLINE_INPUTS/xvfb-debs"
        "repo/scripts/smoke-xvfb-prepare.sh=$SCRIPT_DIR/smoke-xvfb-prepare.sh"
        "repo/scripts/smoke-xvfb-packages.tsv=$SCRIPT_DIR/smoke-xvfb-packages.tsv"
        "repo/scripts/smoke-xvfb-files.tsv=$SCRIPT_DIR/smoke-xvfb-files.tsv"
    )
    fi
elif [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ] \
   || [ "$MODE" = android-emulator-runtime ] || [ "$MODE" = android-peer-build ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("source.tar=$ANDROID_EMULATOR_SOURCE_ARCHIVE")
elif [ "$MODE" = flutter-peer-presentation ]; then
    payload_identity=(-uid 1000 -gid 1000)
    lifecycle_payload_grafts=("source.tar=$FLUTTER_PEER_SOURCE_ARCHIVE")
    if [ "$FLUTTER_INSTALLED_SETTINGS" -ne 0 ]; then
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 12 ]; then
            lifecycle_payload_grafts+=(
                "pa-runtime-candidate.tar.gz=$PA_RUNTIME_CANDIDATE"
                "repo/scripts/test-linux-installed-audio.py=$SCRIPT_DIR/test-linux-installed-audio.py"
                "repo/scripts/verify-pa-runtime-candidate.py=$SCRIPT_DIR/verify-pa-runtime-candidate.py"
            )
        fi
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 9 ]; then
            for obsolete in startwm.sh xorg.conf; do
                obsolete_input=$VM_TRANSIENT/debian-old-$obsolete
                git_closed -C "$REPO_ROOT" show "$DEBIAN_CONFFILE_BASELINE_COMMIT:res/$obsolete" >"$obsolete_input" \
                    || fail 'cannot materialize historical conffile input'
                [ "$(/usr/bin/stat -c '%s' -- "$obsolete_input")" -le 8192 ] \
                    || fail 'historical conffile input exceeds its bound'
                obsolete_sha=$DEBIAN_CONFFILE_STARTWM_SHA256
                [ "$obsolete" != xorg.conf ] || obsolete_sha=$DEBIAN_CONFFILE_XORG_SHA256
                verify_sha256 "$obsolete_input" "$obsolete_sha"
                lifecycle_payload_grafts+=("debian-conffiles/$obsolete=$obsolete_input")
            done
        fi
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 8 ]; then
            lifecycle_payload_grafts+=(
                "debian-upgrade/app-manifest.json=$FLUTTER_APP_STATE_ROOT/$DEBIAN_UPGRADE_APP_COMMIT/linux-x86_64-flutter-app/app-manifest.json"
                "debian-upgrade/librustdesk.so=$FLUTTER_APP_STATE_ROOT/$DEBIAN_UPGRADE_APP_COMMIT/linux-x86_64-flutter-app/bundle/lib/librustdesk.so"
            )
        fi
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 8 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 7 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 4 ] \
           || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 1 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 2 ] \
           || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 9 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 5 ] \
           || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 3 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 10 ] \
           || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 11 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 12 ] \
           || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 13 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 14 ] \
           || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 15 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 16 ] \
           || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 17 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 18 ] \
           || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 19 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 20 ] \
           || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 21 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 22 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 23 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 24 ]; then
            lifecycle_payload_grafts+=(
                "debian-runtime-candidate.tar.gz=$PROJECT_STORAGE/online/candidates/debian-runtime/debian-runtime-candidate.tar.gz"
                "repo/scripts/test-linux-debian-install.py=$SCRIPT_DIR/test-linux-debian-install.py"
            )
        fi
        if [ "$FLUTTER_HEAPTRACK" -eq 1 ]; then
            lifecycle_payload_grafts+=("heaptrack-candidate.tar.gz=$PROJECT_STORAGE/online/candidates/heaptrack/heaptrack-candidate.tar.gz")
        fi
        if [ "$FLUTTER_ALLOCATOR" -eq 1 ]; then
            lifecycle_payload_grafts+=("allocator-observer.c=$SCRIPT_DIR/linux-viewer-allocator.c")
        fi
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 4 ]; then
            lifecycle_payload_grafts+=("polkit-agent-candidate.tar.gz=$PROJECT_STORAGE/online/candidates/polkit-agent/polkit-agent-candidate.tar.gz")
        fi
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 10 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 11 ]; then
            lifecycle_payload_grafts+=(
                "repo/scripts/test-linux-installed-camera.py=$SCRIPT_DIR/test-linux-installed-camera.py"
                "repo/scripts/flutter-peer-camera.py=$SCRIPT_DIR/flutter-peer-camera.py"
            )
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 12 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 13 ] \
             || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 14 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 15 ] \
             || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 16 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 17 ] \
             || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 18 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 19 ] \
             || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 20 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 21 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 22 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 23 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 24 ]; then
            lifecycle_payload_grafts+=(
                "repo/scripts/test-linux-installed-remote.py=$SCRIPT_DIR/test-linux-installed-remote.py"
                "repo/scripts/flutter-peer-netem.py=$SCRIPT_DIR/flutter-peer-netem.py"
            )
            if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 20 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 21 ]; then
                lifecycle_payload_grafts+=("repo/scripts/flutter-peer-soak.py=$SCRIPT_DIR/flutter-peer-soak.py")
            fi
        fi
        lifecycle_payload_grafts+=(
            "settings-probe/probe_client=$ANDROID_PEER_STATE_ROOT/$INSTALLED_SETTINGS_PROBE_COMMIT/linux-x86_64-peer/probe_client"
            "settings-probe/peer-manifest.json=$ANDROID_PEER_STATE_ROOT/$INSTALLED_SETTINGS_PROBE_COMMIT/linux-x86_64-peer/peer-manifest.json"
            "polkit-runtime-candidate.tar.gz=$PROJECT_STORAGE/online/candidates/polkit-runtime/polkit-runtime-candidate.tar.gz"
            "repo/scripts/test-linux-installed-settings.py=$SCRIPT_DIR/test-linux-installed-settings.py"
            "repo/scripts/test-linux-service-receiver-native.py=$SCRIPT_DIR/test-linux-service-receiver-native.py"
            "repo/scripts/test-linux-logind-session-selection.py=$SCRIPT_DIR/test-linux-logind-session-selection.py"
            "repo/res/com.carriez.RustDesk.policy=$REPO_ROOT/res/com.carriez.RustDesk.policy"
        )
    fi
elif [ "$MODE" = dart-audit ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=(
        "source.tar=$DART_SOURCE_ARCHIVE"
        "dart-audit.docker.tar.gz=$DART_AUDIT_IMAGE_ARCHIVE"
    )
elif [ "$MODE" = rust-audit ]; then
    payload_identity=(-uid 1000 -gid 1000)
    lifecycle_payload_grafts=(
        "source.tar=$RUST_AUDIT_SOURCE_ARCHIVE"
        "rust-audit.docker.tar.gz=$RUST_AUDIT_IMAGE_ARCHIVE"
    )
fi
if [ "$MODE" = media-kernel-tests ] || [ "$FLUTTER_CAMERA_NATIVE" -eq 1 ]; then
    media_commit=$FOCUSED_TEST_COMMIT
    [ "$FLUTTER_CAMERA_NATIVE" -eq 0 ] || media_commit=$FLUTTER_PEER_SOURCE_COMMIT
    media_contract="$VM_TRANSIENT/media-contract.json"
    /usr/bin/python3 -I -S - "$media_contract" "$media_commit" "$MEDIA_BOOT_SOURCE" "$MEDIA_GUEST_SOURCE" \
        "$VERIFIER_VM_KERNEL_RELEASE" "$VERIFIER_VM_ROOT_FILESYSTEM_UUID" \
        "$SIZE_VERIFIER_MEDIA_KERNEL_PACKAGE" "$SHA256_VERIFIER_MEDIA_KERNEL_PACKAGE" \
        "$SIZE_VERIFIER_MEDIA_KERNEL" "$SHA256_VERIFIER_MEDIA_KERNEL" \
        "$SHA256_VERIFIER_MEDIA_KERNEL_CONFIG" "$SOURCE_DATE_EPOCH_PIN" "$MEDIA_NOKHWA" "$FLUTTER_CAMERA_NATIVE" "$PIN_SOURCE" "${media_product_sources[@]}" <<'PY'
import hashlib,json,os,re,sys
from pathlib import Path
sources={}
for name,path in zip(('boot.py','guest.py'),sys.argv[3:5]):
    data=Path(path).read_bytes()
    sources[name]={'bytes':len(data),'sha256':hashlib.sha256(data).hexdigest()}
keys=('VERIFIER_VM_KERNEL_RELEASE','VERIFIER_VM_ROOT_FILESYSTEM_UUID',
      'SIZE_VERIFIER_MEDIA_KERNEL_PACKAGE','SHA256_VERIFIER_MEDIA_KERNEL_PACKAGE',
      'SIZE_VERIFIER_MEDIA_KERNEL','SHA256_VERIFIER_MEDIA_KERNEL',
      'SHA256_VERIFIER_MEDIA_KERNEL_CONFIG','SOURCE_DATE_EPOCH_PIN')
pins=dict(zip(keys,sys.argv[5:13]))
nokhwa=sys.argv[13]=='1'
if nokhwa:
    scripts=Path(sys.argv[3]).parent
    for name,path in [('nokhwa.py',scripts/'verifier-media-nokhwa.py'),
                      *((f'product/{name}',scripts.parent/name) for name in sys.argv[16:]),
                      ('product-Cargo.toml',scripts.parent/'Cargo.toml'),
                      ('product-Cargo.lock',scripts.parent/'Cargo.lock'),
                      *((f'backend/{name}',scripts.parent/'libs/nokhwa-bindings-linux'/name)
                        for name in ('Cargo.toml','src/lib.rs','src/capture.rs','README.md','LICENSE')),
                      *((f'probe/{name}',scripts/'camera-native-probe'/name)
                        for name in ('Cargo.toml','Cargo.lock','build.rs','src/main.rs')),
                      *((f'../repo/scripts/{name}',scripts/name) for name in
                        ('verify-vm-entry-preflight.sh','offline-image-provenance.py','online-input-provenance.py'))]:
        data=path.read_bytes()
        sources[name]={'bytes':len(data),'sha256':hashlib.sha256(data).hexdigest()}
    selected=('DEV_CHECK_', 'SHA256_DEV_CHECK_', 'SIZE_DEV_CHECK_',
              'SIZE_VERIFIER_VM_DOCKER_STATIC', 'SHA256_VERIFIER_VM_DOCKER_STATIC',
              'SHA256_CARGO_VENDOR_CLOSURE_V1')
    for line in Path(sys.argv[15]).read_text().splitlines():
        match=re.fullmatch(r'([A-Z0-9_]+)="([^"\n]*)"(?:\s*#.*)?',line)
        if match and match[1].startswith(selected):
            pins[match[1]]=match[2]
with open(sys.argv[1],'x') as output:
    json.dump({'source_commit':sys.argv[2],'sources':sources,'pins':pins,'nokhwa':nokhwa,'application':sys.argv[14]=='1'},output,sort_keys=True)
    output.write('\n')
    os.fchmod(output.fileno(),0o400)
PY
    lifecycle_payload_grafts+=(
        "media/contract.json=$media_contract"
        "media/boot.py=$MEDIA_BOOT_SOURCE"
        "media/guest.py=$MEDIA_GUEST_SOURCE"
        "media/linux-image-6.1.0-50-amd64_6.1.176-1_amd64.deb=$MEDIA_KERNEL_PACKAGE"
    )
    if [ "$MEDIA_NOKHWA" -eq 1 ]; then
        payload_identity=(-uid 1000 -gid 1000)
        for source in "${media_product_sources[@]}"; do
            lifecycle_payload_grafts+=("media/product/$source=$REPO_ROOT/$source")
        done
        lifecycle_payload_grafts+=(
            "media/nokhwa.py=$SCRIPT_DIR/verifier-media-nokhwa.py"
            "media/probe=$SCRIPT_DIR/camera-native-probe"
            "media/backend=$REPO_ROOT/libs/nokhwa-bindings-linux"
            "media/product-Cargo.toml=$REPO_ROOT/Cargo.toml"
            "media/product-Cargo.lock=$REPO_ROOT/Cargo.lock"
            "repo/scripts/online-input-provenance.py=$SCRIPT_DIR/online-input-provenance.py"
            "media/devcheck.docker.tar.gz=$DEV_CHECK_IMAGE_ARCHIVE"
            "media/cargo-vendor=$CARGO_VENDOR_ROOT"
            "media/cargo-vendor-config.toml=$CARGO_VENDOR_CONFIG"
        )
    fi
fi
vm_iso_command /usr/bin/xorriso -as mkisofs -quiet -iso-level 3 -volid RD_VERIFIER_INPUTS \
    -joliet -rock -dir-mode 0555 "${payload_identity[@]}" -graft-points -output "$PAYLOAD" \
    "guest.sh=$GUEST_SCRIPT" \
    "repo/scripts/verify.sh=$VERIFY_SCRIPT" \
    "repo/scripts/verify-release.sh=$VERIFY_RELEASE_SOURCE" \
    "repo/scripts/build-release.sh=$RELEASE_PARENT_SOURCE" \
    "repo/scripts/publish-github-release.sh=$RELEASE_PUBLISHER_SOURCE" \
    "repo/scripts/finalize-release-set.py=$RELEASE_FINALIZER_SOURCE" \
    "repo/scripts/verify-release-workspace-runtime.sh=$RELEASE_WORKSPACE_RUNTIME_TEST" \
    "repo/scripts/fork-version.sh=$FORK_VERSION_SOURCE" \
    "repo/scripts/apple-conform-check.sh=$APPLE_CHECK_SOURCE" \
    "repo/scripts/apple-toolchain-release.py=$APPLE_TOOLCHAIN_RELEASE_SOURCE" \
    "repo/scripts/smoke-flutter-peer-presentation.sh=$FLUTTER_PEER_SOURCE" \
    "repo/scripts/finalize-flutter-tools-offline.sh=$FLUTTER_TOOLS_FINALIZER_SOURCE" \
    "repo/scripts/frb-codegen.sh=$FRB_CODEGEN_SOURCE" \
    "repo/scripts/dart-verify.sh=$DART_VERIFY_SOURCE" \
    "repo/scripts/smoke-server.sh=$SMOKE_SERVER_SOURCE" \
    "repo/scripts/audit.sh=$RUST_AUDIT_SOURCE" \
    "repo/scripts/rust-audit-policy.py=$RUST_AUDIT_POLICY_SOURCE" \
    "repo/scripts/verify-rust-audit-authority.py=$RUST_AUDIT_CHECKER" \
    "repo/scripts/Dockerfile.audit=$RUST_AUDIT_DOCKERFILE_SOURCE" \
    "repo/scripts/gen-android-keystore.sh=$ANDROID_KEYSTORE_SOURCE" \
    "repo/scripts/android-keystore-generate.sh=$ANDROID_KEYSTORE_INNER" \
    "repo/scripts/verify-android-keystore-authority.py=$ANDROID_KEYSTORE_CHECKER" \
    "repo/scripts/build-android.sh=$ANDROID_BUILDER_SOURCE" \
    "repo/scripts/android-apk-build.sh=$ANDROID_APK_BUILD_SOURCE" \
    "repo/scripts/verify-android-builder-authority.py=$ANDROID_BUILDER_CHECKER" \
    "repo/scripts/test-android-gradle-cache.sh=$ANDROID_GRADLE_SOURCE" \
    "repo/scripts/verify-android-gradle-authority.py=$ANDROID_GRADLE_CHECKER" \
    "repo/scripts/verify-android-builder-image-authority.py=$ANDROID_BUILDER_IMAGE_CHECKER" \
    "repo/scripts/verify-deb-builder-image-authority.py=$DEB_BUILDER_IMAGE_CHECKER" \
    "repo/scripts/build-debian.sh=$DEBIAN_BUILDER_SOURCE" \
    "repo/scripts/verify-debian-builder-authority.py=$DEBIAN_BUILDER_AUTHORITY_CHECKER" \
    "repo/scripts/stage-debian-systemd-runtime-libs.sh=$SYSTEMD_RUNTIME_LIBS_SOURCE" \
    "repo/scripts/smoke-debian-systemd-lifecycle-guest.sh=$SYSTEMD_LIFECYCLE_GUEST_SOURCE" \
    "repo/scripts/smoke-debian-systemd-loginctl.sh=$SYSTEMD_LOGINCTL_SOURCE" \
    "repo/scripts/verify-debian-package-authority.py=$DEBIAN_PACKAGE_AUTHORITY_SOURCE" \
    "repo/scripts/verify-win-helper-image-authority.py=$WIN_HELPER_IMAGE_CHECKER" \
    "repo/scripts/verify-windows-helper-authority.py=$WINDOWS_HELPER_AUTHORITY_CHECKER" \
    "repo/scripts/test-windows-helper-vm-runtime.sh=$WINDOWS_HELPER_RUNTIME_TEST" \
    "repo/scripts/Dockerfile.android-builder=$ANDROID_BUILDER_DOCKERFILE" \
    "repo/scripts/Dockerfile.deb-builder=$DEB_BUILDER_DOCKERFILE" \
    "repo/scripts/Dockerfile.win-helper=$WIN_HELPER_DOCKERFILE" \
    "repo/scripts/Dockerfile.builder-bootstrap-seal=$BUILDER_BOOTSTRAP_SEAL_DOCKERFILE" \
    "repo/scripts/Dockerfile.android-builder-certify=$ANDROID_BUILDER_CERTIFICATION_DOCKERFILE" \
    "repo/scripts/Dockerfile.deb-builder-certify=$DEB_BUILDER_CERTIFICATION_DOCKERFILE" \
    "repo/scripts/Dockerfile.win-helper-certify=$WIN_HELPER_CERTIFICATION_DOCKERFILE" \
    "repo/scripts/windows-helper-runtime.sh=$WINDOWS_HELPER_RUNTIME_SOURCE" \
    "repo/scripts/windows-helper-extract-kernel.py=$WINDOWS_HELPER_EXTRACTOR" \
    "repo/scripts/windows-golden-inspect.sh=$WINDOWS_GOLDEN_INSPECTOR" \
    "repo/scripts/build-windows-vm.sh=$WINDOWS_BUILD_SOURCE" \
    "repo/scripts/provision-windows-vm.sh=$WINDOWS_PROVISION_SOURCE" \
    "repo/scripts/verify-windows-golden.sh=$WINDOWS_GOLDEN_SOURCE" \
    "repo/scripts/android-rust-check.sh=$ANDROID_RUST_SOURCE" \
    "repo/scripts/smoke-android-emulator-boot.sh=$ANDROID_EMULATOR_BOOT_SOURCE" \
    "repo/scripts/android-peer-soak.py=$SCRIPT_DIR/android-peer-soak.py" \
    "repo/scripts/android-peer-input.py=$SCRIPT_DIR/android-peer-input.py" \
    "repo/scripts/android-emulator-app-check.sh=$ANDROID_EMULATOR_APP_SOURCE" \
    "repo/scripts/android-emulator-runtime-check.sh=$ANDROID_EMULATOR_RUNTIME_SOURCE" \
    "repo/scripts/AndroidRecentsDismiss.java=$ANDROID_RECENTS_DRIVER_SOURCE" \
    "repo/scripts/android-emulator-frame-observer-dependencies.tsv=$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES" \
    "repo/scripts/verify-android-emulator-apk.py=$ANDROID_EMULATOR_APK_VERIFIER" \
    "repo/scripts/verify-android-apk-manifest.py=$ANDROID_APK_MANIFEST_VERIFIER" \
    "repo/scripts/publish-artifact-result.py=$ARTIFACT_RESULT_PUBLISHER_SOURCE" \
    "repo/scripts/offline-image-provenance.py=$OFFLINE_IMAGE_PROVENANCE_SOURCE" \
    "repo/scripts/online-fetch.sh=$ONLINE_FETCH_SOURCE" \
    "repo/scripts/online-fetch-vm.sh=$ONLINE_FETCH_VM_SOURCE" \
    "repo/scripts/online-fetch-vm-guest.sh=$ONLINE_FETCH_VM_GUEST_SOURCE" \
    "repo/scripts/verify-online-fetch-vm-entry.sh=$ONLINE_FETCH_ENTRY_PREFLIGHT" \
    "repo/scripts/verify-online-fetch-container-authority.py=$ONLINE_FETCH_AUTHORITY_CHECKER" \
    "repo/scripts/verify-online-fetch-virtiofs-rename.py=$ONLINE_FETCH_RENAME_CHECKER" \
    "repo/scripts/launch-landlocked-virtiofsd.py=$VIRTIOFSD_LAUNCHER" \
    "repo/scripts/online-pub-cache-output.py=$ONLINE_PUB_CACHE_OUTPUT_SOURCE" \
    "repo/scripts/online-gradle-output.py=$ONLINE_GRADLE_OUTPUT_SOURCE" \
    "repo/scripts/verify-online-fetch-gradle-output-authority.py=$ONLINE_GRADLE_OUTPUT_AUTHORITY_CHECKER" \
    "repo/scripts/android-gradle-cache.py=$ANDROID_GRADLE_CACHE_PROJECTOR" \
    "repo/flutter/android/gradle/wrapper/gradle-wrapper.properties=$ANDROID_GRADLE_WRAPPER_PROPERTIES" \
    "repo/scripts/dart-audit.sh=$DART_AUDIT_SOURCE" \
    "repo/scripts/dart-audit-result.py=$DART_AUDIT_RESULT_SOURCE" \
    "repo/scripts/verify-dart-audit-authority.py=$DART_AUDIT_CHECKER" \
    "repo/scripts/verify-vm-entry-preflight.sh=$ENTRY_PREFLIGHT" \
    "repo/scripts/verify-scan.sh=$VERIFY_SCAN_SOURCE" \
    "repo/scripts/verify-private-tree-closure.py=$CLEANUP_HELPER" \
    "repo/scripts/vm-transient-storage.py=$VM_STORAGE_SOURCE" \
    "repo/scripts/vm-transient-storage.sh=$SCRIPT_DIR/vm-transient-storage.sh" \
    "repo/scripts/vm-host-network.py=$VM_HOST_NETWORK_SOURCE" \
    "repo/scripts/smoke-verifier-vm-authority.sh=$OUTER_SOURCE" \
    "repo/scripts/test-verifier-vm-run-admission.sh=$RUN_ADMISSION_TEST" \
    "repo/scripts/android-peer-artifact.py=$ANDROID_PEER_ARTIFACT_SOURCE" \
    "repo/scripts/test-android-peer-artifact.py=$ANDROID_PEER_ARTIFACT_TEST" \
    "repo/scripts/test-android-runtime-progress.py=$ANDROID_RUNTIME_PROGRESS_TEST" \
    "repo/scripts/bounded-unix-stream-capture.py=$CAPTURE_HELPER" \
    "repo/scripts/linux-flutter-artifact.py=$LINUX_FLUTTER_ARTIFACT_SOURCE" \
    "repo/scripts/test-linux-flutter-artifact.py=$LINUX_FLUTTER_ARTIFACT_TEST" \
    "repo/scripts/smoke-verifier-vm-authority-guest.sh=$GUEST_SCRIPT" \
    "repo/scripts/lib.sh=$LIB_SOURCE" "repo/scripts/pins.env=$PIN_SOURCE" \
    "repo/scripts/verifier-vm-base-metadata.sh=$BASE_METADATA_SOURCE" \
    "repo/requirements.html=$REQUIREMENTS_SOURCE" \
    "repo/HARDENING_STATUS.md=$HARDENING_SOURCE" \
    "repo/res/rustdesk.service=$SYSTEMD_UNIT_SOURCE" \
    "repo/scripts/Dockerfile.devcheck=$DEV_CHECK_DOCKERFILE_SOURCE" \
    "docker.tgz=$DOCKER_BUNDLE" \
    "git.deb=$GIT_PACKAGE" \
    "${lifecycle_payload_grafts[@]}"
/usr/bin/chmod 0400 "$PAYLOAD"
[ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$PAYLOAD")" = \
  "$HOST_UID:$HOST_GID:400:1" ] \
    || fail 'read-only payload media metadata differs'
/usr/bin/mkdir "$RUN/seed"
/usr/bin/chmod 0700 "$RUN/seed"
guest_invocation="bash /mnt/rustdesk-verifier-inputs/guest.sh /mnt/rustdesk-verifier-inputs/docker.tgz /mnt/rustdesk-verifier-inputs/repo/scripts/verify-vm-entry-preflight.sh $VERIFIER_VM_DOCKER_VERSION $SIZE_VERIFIER_VM_DOCKER_STATIC $SHA256_VERIFIER_VM_DOCKER_STATIC $VERIFIER_VM_KERNEL_RELEASE $VERIFIER_VM_ROOT_FILESYSTEM_UUID"
if [ "$MODE" = media-kernel-tests ]; then
    guest_invocation='python3 -I -S /mnt/rustdesk-verifier-inputs/media/boot.py --prepare'
elif [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
    guest_invocation+=" --$MODE $FOCUSED_TEST_COMMIT $FOCUSED_TEST_TREE"
    if [ "$ENGINE_COMPOSITOR_ONLY" -eq 1 ]; then
        guest_invocation+=' --compositor'
    fi
elif [ "$MODE" = debian-systemd-lifecycle ]; then
    guest_invocation+=" --debian-systemd-lifecycle /mnt/rustdesk-verifier-inputs/devcheck.docker.tar.gz /mnt/rustdesk-verifier-inputs/artifact/rustdesk-x86_64.deb $LIFECYCLE_ARTIFACT_SHA256 $LIFECYCLE_COMMIT"
elif [ "$MODE" = network-impairment-probe ]; then
    guest_invocation+=' --network-impairment-tests'
elif [ "$MODE" = android-execution-probe ]; then
    guest_invocation+=' --android-execution-probe'
elif [ "$MODE" = android-runtime-log-tests ]; then
    guest_invocation+=' --android-runtime-log-tests'
elif [ "$MODE" = fixed-archive-tests ]; then
    guest_invocation+=' --fixed-archive-tests'
elif [ "$MODE" = pe-canonicalizer-tests ]; then
    guest_invocation+=' --pe-canonicalizer-tests'
elif [ "$MODE" = windows-service-result-tests ]; then
    guest_invocation+=' --windows-service-result-tests'
elif [ "$MODE" = debian-elf-role-tests ]; then
    guest_invocation+=' --debian-elf-role-tests'
elif [ "$MODE" = debian-polkit-tests ]; then
    guest_invocation+=' --debian-polkit-tests'
elif [ "$MODE" = debian-package-tests ] || [ "$MODE" = linux-launcher-tests ] || [ "$MODE" = libyuv-port-tests ]; then
    guest_invocation+=" --$MODE"
elif [ "$MODE" = debian-maintainer-tests ]; then
    guest_invocation+=' --debian-maintainer-tests'
elif [ "$MODE" = dependency-inventory ]; then
    guest_invocation+=" --dependency-inventory $inventory_index_sha $inventory_helper_sha"
elif [ "$MODE" = ledger-token-count ]; then
    guest_invocation+=" --ledger-token-count $ledger_input_sha $ledger_recipe_sha"
    if [ "$COUNT_REQUIREMENTS" -eq 1 ]; then
        guest_invocation+=" $requirements_input_sha"
    fi
elif [ "$MODE" = host-network-tests ]; then
    guest_invocation+=" --host-network-tests"
elif [ "$MODE" = linux-service-receiver-tests ]; then
    linux_receiver_guest_flag=--linux-service-receiver-tests
    if [ "$LINUX_RECEIVER_PROFILE" = convergence-failure ]; then
        linux_receiver_guest_flag=--linux-service-convergence-failure-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = notification-failure ]; then
        linux_receiver_guest_flag=--linux-service-notification-failure-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = network-drain ]; then
        linux_receiver_guest_flag=--linux-service-network-drain-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = authorization-timeout ]; then
        linux_receiver_guest_flag=--linux-service-authorization-timeout-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = committed-requester-exit ]; then
        linux_receiver_guest_flag=--linux-service-committed-requester-exit-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = startup ]; then
        linux_receiver_guest_flag=--linux-service-startup-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = incumbent ]; then
        linux_receiver_guest_flag=--linux-service-incumbent-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = collision ]; then
        linux_receiver_guest_flag=--linux-service-collision-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = exclusive ]; then
        linux_receiver_guest_flag=--linux-service-exclusive-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = desktop-exclusive ]; then
        linux_receiver_guest_flag=--linux-service-desktop-exclusive-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = crash ]; then
        linux_receiver_guest_flag=--linux-service-crash-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = child-crash ]; then
        linux_receiver_guest_flag=--linux-service-child-crash-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = parent-death ]; then
        linux_receiver_guest_flag=--linux-service-parent-death-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = handoff ]; then
        linux_receiver_guest_flag=--linux-service-handoff-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = openrc ]; then
        linux_receiver_guest_flag=--linux-service-openrc-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = limiter ]; then
        linux_receiver_guest_flag=--linux-service-limiter-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = owner-access ]; then
        linux_receiver_guest_flag=--linux-service-owner-access-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = stopped-child ]; then
        linux_receiver_guest_flag=--linux-service-stopped-child-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = record-cleanup ]; then
        linux_receiver_guest_flag=--linux-service-record-cleanup-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = recovery-refusal ]; then
        linux_receiver_guest_flag=--linux-service-recovery-refusal-tests
    fi
    guest_invocation+=" $linux_receiver_guest_flag $ANDROID_RUNTIME_PEER_COMMIT $ANDROID_RUNTIME_PEER_TREE $ANDROID_RUNTIME_PEER_MANIFEST_SHA256 $FOCUSED_TEST_COMMIT"
elif [ "$MODE" = linux-flutter-artifact-tests ]; then
    guest_invocation+=' --linux-flutter-artifact-tests'
elif [ "$MODE" = android-frame-tests ] || [ "$MODE" = x11-display-tests ]; then
    guest_invocation+=" --$MODE"
    if [ "$X11_CLIPBOARD_ONLY" -eq 1 ]; then
        guest_invocation+=' --clipboard-listener'
    elif [ "$X11_KEY_INPUT_ONLY" -eq 1 ]; then
        guest_invocation+=' --key-input'
    elif [ "$X11_FOCUS_ONLY" -eq 1 ]; then
        guest_invocation+=' --focus'
    elif [ "$X11_CAPTURE_MAPPING_ONLY" -eq 1 ]; then
        guest_invocation+=' --capture-mapping'
    elif [ "$X11_CAPTURE_AUTH_ONLY" -eq 1 ]; then
        guest_invocation+=' --capture-auth'
    elif [ "$X11_CONTEXTS_ONLY" -eq 1 ]; then
        guest_invocation+=' --contexts'
    elif [ "$X11_MONITOR_TOPOLOGY_ONLY" -eq 1 ]; then
        guest_invocation+=' --monitor-topology'
    elif [ "$X11_CURSOR_IMAGE_ONLY" -eq 1 ]; then
        guest_invocation+=' --cursor-image'
    fi
elif [ "$MODE" = hbb-common-fs ]; then
    guest_invocation+=" --hbb-common-fs /mnt/rustdesk-verifier-inputs/source.tar $RUST_TEST_SOURCE_COMMIT $RUST_TEST_SOURCE_TREE $RUST_TEST_SOURCE_ARCHIVE_SHA256"
    if [ "$HBB_LOGIND_NATIVE" -eq 1 ]; then
        guest_invocation+=' --native-logind'
    elif [ "$HBB_FUSE_READ_TESTS" -eq 1 ]; then
        guest_invocation+=' --fuse-reads'
    elif [ "$HBB_SEND_DIGEST_TESTS" -eq 1 ]; then
        guest_invocation+=' --send-digest'
    elif [ "$RUST_TEST_PROFILE" = file-send-log ]; then
        guest_invocation+=' --file-send-log'
    elif [ "$RUST_TEST_PROFILE" = file-metadata ]; then
        guest_invocation+=' --file-metadata'
    elif [ "$RUST_TEST_PROFILE" = writer-retirement ]; then
        guest_invocation+=' --writer-retirement'
    elif [ "$RUST_TEST_PROFILE" = version-number ]; then
        guest_invocation+=' --version-number'
    elif [ "$RUST_TEST_PROFILE" = nfc-conformance ]; then
        guest_invocation+=' --nfc-conformance'
    elif [ "$RUST_TEST_PROFILE" = prs-derivation ]; then
        guest_invocation+=' --prs-derivation'
    elif [ "$RUST_TEST_PROFILE" = guess-limiter ]; then
        guest_invocation+=' --guess-limiter'
    elif [ "$RUST_TEST_PROFILE" = compression ]; then
        guest_invocation+=' --compression'
    elif [ "$RUST_TEST_PROFILE" = file-logging ]; then
        guest_invocation+=' --file-logging'
    elif [ "$RUST_TEST_PROFILE" = protobuf-parser ]; then
        guest_invocation+=' --protobuf-parser'
    elif [ "$RUST_TEST_PROFILE" = tcp-key-transition ]; then
        guest_invocation+=' --tcp-key-transition'
    elif [ "$RUST_TEST_PROFILE" = config-options ]; then
        guest_invocation+=' --config-options'
        if [ "$HBB_CONFIG_NATIVE" -eq 1 ]; then
            guest_invocation+=' --native-service-config'
        fi
    fi
elif [ "$MODE" = cpace-recovery-tests ]; then
    guest_invocation+=" --cpace-recovery-tests /mnt/rustdesk-verifier-inputs/source.tar $RUST_TEST_SOURCE_COMMIT $RUST_TEST_SOURCE_TREE $RUST_TEST_SOURCE_ARCHIVE_SHA256"
elif [ "$MODE" = linux-pa-authority-tests ]; then
    guest_invocation+=" --linux-pa-authority-tests /mnt/rustdesk-verifier-inputs/source.tar $RUST_TEST_SOURCE_COMMIT $RUST_TEST_SOURCE_TREE $RUST_TEST_SOURCE_ARCHIVE_SHA256"
    if [ "$LINUX_PA_PLAYBACK" -eq 1 ]; then
        guest_invocation+=' --playback'
    fi
elif [ "$MODE" = linux-service-uid-tests ]; then
    guest_invocation+=" --linux-service-uid-tests /mnt/rustdesk-verifier-inputs/source.tar $RUST_TEST_SOURCE_COMMIT $RUST_TEST_SOURCE_TREE $RUST_TEST_SOURCE_ARCHIVE_SHA256"
elif [ "$MODE" = linux-ipc-parent-tests ]; then
    guest_invocation+=" --linux-ipc-parent-tests /mnt/rustdesk-verifier-inputs/source.tar $RUST_TEST_SOURCE_COMMIT $RUST_TEST_SOURCE_TREE $RUST_TEST_SOURCE_ARCHIVE_SHA256"
elif [ "$MODE" = linux-systemd-notification-tests ]; then
    guest_invocation+=" --linux-systemd-notification-tests /mnt/rustdesk-verifier-inputs/source.tar $RUST_TEST_SOURCE_COMMIT $RUST_TEST_SOURCE_TREE $RUST_TEST_SOURCE_ARCHIVE_SHA256"
elif [ "$MODE" = android-rust-lifecycle-tests ]; then
    guest_invocation+=" --android-rust-lifecycle-tests /mnt/rustdesk-verifier-inputs/source.tar $RUST_TEST_SOURCE_COMMIT $RUST_TEST_SOURCE_TREE $RUST_TEST_SOURCE_ARCHIVE_SHA256"
    if [ "${#NAMED_TEST_ARGUMENTS[@]}" -ne 0 ]; then
        guest_invocation+=" --named-tests ${NAMED_TEST_ARGUMENTS[*]}"
    elif [ "$RUST_TEST_PROFILE" != integration ]; then
        guest_invocation+=" --$RUST_TEST_PROFILE"
    fi
elif [ "$MODE" = android-rust-target-check ]; then
    guest_invocation+=" --android-rust-target-check /mnt/rustdesk-verifier-inputs/source.tar $RUST_TEST_SOURCE_COMMIT $RUST_TEST_SOURCE_TREE $RUST_TEST_SOURCE_ARCHIVE_SHA256"
elif [ "$MODE" = apple-conform ]; then
    guest_invocation+=" --apple-conform /mnt/rustdesk-verifier-inputs/source.tar $APPLE_SOURCE_COMMIT $APPLE_SOURCE_TREE $APPLE_SOURCE_ARCHIVE_SHA256"
    if [ "$APPLE_CURSOR_ONLY" -eq 1 ]; then
        guest_invocation+=" --cursor-compile"
    elif [ "$APPLE_FILE_MODE_ONLY" -eq 1 ]; then
        guest_invocation+=" --file-mode-compile"
    fi
elif [ "$MODE" = flutter-model-tests ]; then
    guest_invocation+=" --flutter-model-tests /mnt/rustdesk-verifier-inputs/source.tar $FLUTTER_SOURCE_COMMIT $FLUTTER_SOURCE_TREE $FLUTTER_SOURCE_ARCHIVE_SHA256"
    if [ "$FLUTTER_TEST_PROFILE" != models ]; then
        guest_invocation+=" --$FLUTTER_TEST_PROFILE"
    fi
elif [ "$MODE" = android-owner-tests ]; then
    guest_invocation+=" --android-owner-tests /mnt/rustdesk-verifier-inputs/source.tar $ANDROID_OWNER_SOURCE_COMMIT $ANDROID_OWNER_SOURCE_TREE $ANDROID_OWNER_SOURCE_ARCHIVE_SHA256"
elif [ "$MODE" = android-peer-build ]; then
    guest_invocation+=" --android-peer-build /mnt/rustdesk-verifier-inputs/source.tar $ANDROID_EMULATOR_SOURCE_COMMIT $ANDROID_EMULATOR_SOURCE_TREE $ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256"
    if [ "$SERVER_GUESS_LIMITER" -eq 1 ]; then
        guest_invocation+=" --linux-server-limiter-tests"
    elif [ "$SERVICE_ARTIFACT_ONLY" -eq 1 ]; then
        guest_invocation+=" --linux-service-artifact-build"
    elif [ "$PEER_BUILD_PROFILE" = bounded ]; then
        guest_invocation+=" --linux-service-build"
    fi
elif [ "$MODE" = cm-file-replay ]; then
    guest_invocation+=" --cm-file-replay /mnt/rustdesk-verifier-inputs/source.tar $ANDROID_EMULATOR_SOURCE_COMMIT $ANDROID_EMULATOR_SOURCE_TREE $ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256"
    if [ "$CM_DIRECTORY_DOWNLOAD" -eq 1 ]; then
        guest_invocation+=' --directory-download'
    fi
elif [ "$MODE" = android-emulator-boot ]; then
    guest_invocation+=" --android-emulator-boot /mnt/rustdesk-verifier-inputs/source.tar $ANDROID_EMULATOR_SOURCE_COMMIT $ANDROID_EMULATOR_SOURCE_TREE $ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256"
    if [ "$ANDROID_STORAGE_TESTS" -eq 1 ]; then
        guest_invocation+=' --storage-key-tests'
    fi
elif [ "$MODE" = android-emulator-app ]; then
    guest_invocation+=" --android-emulator-app /mnt/rustdesk-verifier-inputs/source.tar $ANDROID_EMULATOR_SOURCE_COMMIT $ANDROID_EMULATOR_SOURCE_TREE $ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256"
elif [ "$MODE" = android-emulator-runtime ]; then
    guest_invocation+=" --android-emulator-runtime /mnt/rustdesk-verifier-inputs/source.tar $ANDROID_EMULATOR_SOURCE_COMMIT $ANDROID_EMULATOR_SOURCE_TREE $ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256 $ANDROID_RUNTIME_ARTIFACT_COMMIT $ANDROID_RUNTIME_ARTIFACT_TREE $ANDROID_RUNTIME_APK_SHA256 $ANDROID_TEST_APK_SHA256 $ANDROID_RUNTIME_SCENARIO"
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        guest_invocation+=" $ANDROID_RUNTIME_PEER_COMMIT $ANDROID_RUNTIME_PEER_TREE $ANDROID_RUNTIME_PEER_MANIFEST_SHA256"
    fi
    [ -z "$ANDROID_RUNTIME_EXTENSION" ] || guest_invocation+=" $ANDROID_RUNTIME_EXTENSION"
elif [ "$MODE" = flutter-peer-presentation ]; then
    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        guest_invocation+=" --linux-flutter-app-build /mnt/rustdesk-verifier-inputs/source.tar $FLUTTER_PEER_SOURCE_COMMIT $FLUTTER_PEER_SOURCE_TREE $FLUTTER_PEER_SOURCE_ARCHIVE_SHA256 '$FLUTTER_APP_BUILD_CONTEXT' '$FLUTTER_APP_ENGINE_CONTEXT'"
    else
        guest_invocation+=" --linux-flutter-app-replay /mnt/rustdesk-verifier-inputs/source.tar $FLUTTER_PEER_SOURCE_COMMIT $FLUTTER_PEER_SOURCE_TREE $FLUTTER_PEER_SOURCE_ARCHIVE_SHA256 $FLUTTER_APP_COMMIT $FLUTTER_APP_TREE $FLUTTER_APP_RECIPE_SHA256 $FLUTTER_APP_EXPECTED_MANIFEST_SHA256 '$FLUTTER_APP_BUILD_CONTEXT' '$FLUTTER_APP_ENGINE_CONTEXT'"
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 24 ]; then
            guest_invocation+=' --installed-remote-expired'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 23 ]; then
            guest_invocation+=' --installed-remote-input-animation-congestion'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 22 ]; then
            guest_invocation+=' --installed-remote-input-animation'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 21 ]; then
            guest_invocation+=' --installed-remote-input-congestion-soak'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 20 ]; then
            guest_invocation+=' --installed-remote-input-soak'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 19 ]; then
            guest_invocation+=' --installed-remote-input-congestion'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 18 ]; then
            guest_invocation+=' --installed-remote-input-loss'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 17 ]; then
            guest_invocation+=' --installed-remote-input-recovery'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 16 ]; then
            guest_invocation+=' --installed-remote-backoff'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 15 ]; then
            guest_invocation+=' --installed-remote-congestion'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 14 ]; then
            guest_invocation+=' --installed-remote-loss'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 13 ]; then
            guest_invocation+=' --installed-remote-network'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 12 ]; then
            guest_invocation+=' --installed-remote'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 11 ]; then
            guest_invocation+=' --installed-camera-busy'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 10 ]; then
            guest_invocation+=' --installed-camera'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 9 ]; then
            guest_invocation+=' --debian-candidate-conffiles'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 8 ]; then
            guest_invocation+=' --debian-candidate-upgrade'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 7 ]; then
            guest_invocation+=' --debian-candidate-install'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 6 ]; then
            guest_invocation+=' --debian-candidate-package'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 5 ]; then
            guest_invocation+=' --installed-settings-concurrent-stop'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 4 ]; then
            guest_invocation+=' --installed-settings-graphical'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 3 ]; then
            guest_invocation+=' --installed-settings-admin-failure'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 2 ]; then
            guest_invocation+=' --installed-settings-uncertain'
        elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 1 ]; then
            guest_invocation+=' --installed-settings'
        fi
        [ "$FLUTTER_VIEWER_SUSPEND" -eq 0 ] || guest_invocation+=' --viewer-suspend'
        [ "$FLUTTER_SCREENSHOT_SAVE" -eq 0 ] || guest_invocation+=' --screenshot-save'
        [ "$FLUTTER_RECORDING_DIRECTORY" -ne 1 ] || guest_invocation+=' --recording-directory'
        [ "$FLUTTER_RECORDING_DIRECTORY" -ne 2 ] || guest_invocation+=' --incoming-recording'
        [ "$FLUTTER_VIEW_SCALING" -eq 0 ] || guest_invocation+=' --view-scaling'
        [ "$FLUTTER_SESSION_CLOSE" -ne 1 ] || guest_invocation+=' --session-close'
        [ "$FLUTTER_MONITOR_SWITCH" -ne 1 ] || guest_invocation+=' --monitor-switch'
        [ "$FLUTTER_RECENT_SEARCH" -eq 0 ] || guest_invocation+=' --recent-search'
        [ "$FLUTTER_ACCOUNT_STORES" -eq 0 ] || guest_invocation+=' --account-stores'
        [ "$FLUTTER_NATIVE_COMPONENTS" -eq 0 ] || guest_invocation+=' --native-components'
        [ "$FLUTTER_MONITOR_SWITCH" -ne 2 ] || guest_invocation+=' --monitor-burst'
        [ "$FLUTTER_SESSION_CLOSE" -ne 3 ] || guest_invocation+=' --wake-lock'
        [ "$FLUTTER_IMAGE_QUALITY" -eq 0 ] || guest_invocation+=' --image-quality'
        [ "$FLUTTER_QUALITY_RESTART" -eq 0 ] || guest_invocation+=' --quality-restart'
        [ "$FLUTTER_IMAGE_QUALITY_SAVE_FAILURE" -eq 0 ] || guest_invocation+=' --image-quality-save-failure'
        [ "$FLUTTER_AUDIO_MUTE" -eq 0 ] || guest_invocation+=' --audio-mute'
        [ "$FLUTTER_SESSION_CLOSE" -ne 2 ] || guest_invocation+=' --background-close'
        [ "$FLUTTER_THEME_RESTART" -eq 0 ] || guest_invocation+=' --theme-restart'
        [ "$FLUTTER_LANGUAGE_RESTART" -ne 1 ] || guest_invocation+=' --language-restart'
        [ "$FLUTTER_LANGUAGE_RESTART" -ne 2 ] || guest_invocation+=' --language-direction'
        [ "$FLUTTER_THEME_APPEARANCE" -eq 0 ] || guest_invocation+=' --theme-appearance'
        [ "$FLUTTER_THEME_SAVE_FAILURE" -eq 0 ] || guest_invocation+=' --theme-save-failure'
        [ "$FLUTTER_VIEWER_ISOLATION" -eq 0 ] || guest_invocation+=' --viewer-isolation'
        [ "$FLUTTER_CAMERA_UNAVAILABLE" -eq 0 ] || guest_invocation+=' --camera-unavailable'
        [ "$FLUTTER_CAMERA_SHARED" -eq 0 ] || guest_invocation+=' --camera-shared'
        [ "$FLUTTER_CAMERA_BUSY" -eq 0 ] || guest_invocation+=' --camera-busy'
        [ "$FLUTTER_VIEWER_SOAK" -eq 0 ] || guest_invocation+=' --viewer-soak'
        [ "$FLUTTER_INPUT_LATENCY" -eq 0 ] || guest_invocation+=' --input-latency'
        [ "$FLUTTER_INPUT_SOAK" -eq 0 ] || guest_invocation+=' --input-soak'
        case "$FLUTTER_CREDENTIAL_RESTART" in
            1) guest_invocation+=' --credential-restart' ;;
            2) guest_invocation+=' --credential-rotation' ;;
            3) guest_invocation+=' --credential-forget' ;;
            4) guest_invocation+=' --credential-menu' ;;
            5) guest_invocation+=' --credential-menu-accessible' ;;
            6) guest_invocation+=' --credential-retry' ;;
        esac
        [ "$FLUTTER_CLIPBOARD_TEXT" -ne 1 ] || guest_invocation+=' --clipboard-text'
        [ "$FLUTTER_CLIPBOARD_TEXT" -ne 2 ] || guest_invocation+=' --clipboard-images'
        case "$FLUTTER_MOUSE_INPUT" in
            1) guest_invocation+=' --mouse-input' ;;
            2) guest_invocation+=' --mouse-retirement' ;;
        esac
        case "$FLUTTER_KEYBOARD_INPUT" in
            1) guest_invocation+=' --keyboard-input' ;;
            2) guest_invocation+=' --keyboard-retirement' ;;
            3) guest_invocation+=' --keyboard-modes' ;;
            6) guest_invocation+=' --keyboard-restart' ;;
            7) guest_invocation+=' --keyboard-save-failure' ;;
            8) guest_invocation+=' --keyboard-translate' ;;
            9) guest_invocation+=' --keyboard-repeat' ;;
            4) guest_invocation+=' --view-only' ;;
            5) guest_invocation+=' --view-only-save-failure' ;;
        esac
        case "$FLUTTER_NETWORK_IMPAIRMENT" in
            1) guest_invocation+=' --network-impairment' ;;
            2) guest_invocation+=' --network-loss' ;;
            3) guest_invocation+=' --network-congestion' ;;
            4) guest_invocation+=' --input-recovery' ;;
            5) guest_invocation+=' --input-loss' ;;
            6) guest_invocation+=' --input-congestion' ;;
            7) guest_invocation+=' --congestion-soak' ;;
            8) guest_invocation+=' --input-congestion-soak' ;;
        esac
    fi
elif [ "$MODE" = dart-audit ]; then
    guest_invocation+=" --dart-audit /mnt/rustdesk-verifier-inputs/source.tar $DART_SOURCE_COMMIT $DART_SOURCE_TREE $DART_SOURCE_ARCHIVE_SHA256 /mnt/rustdesk-verifier-inputs/dart-audit.docker.tar.gz"
elif [ "$MODE" = rust-audit ]; then
    guest_invocation+=" --rust-audit /mnt/rustdesk-verifier-inputs/source.tar $RUST_AUDIT_SOURCE_COMMIT $RUST_AUDIT_SOURCE_TREE $RUST_AUDIT_SOURCE_ARCHIVE_SHA256 /mnt/rustdesk-verifier-inputs/rust-audit.docker.tar.gz"
fi
guest_report=VERIFIER_VM_CLOUD_INIT
guest_output=') 2>&1 | /usr/bin/python3 -I -S /mnt/rustdesk-verifier-inputs/repo/scripts/bounded-unix-stream-capture.py --guest-output'
if [ "$FLUTTER_CAMERA_NATIVE" -eq 1 ]; then
    guest_invocation="python3 -I -S /mnt/rustdesk-verifier-inputs/media/boot.py --prepare -- $guest_invocation"
    guest_report=MEDIA_APPLICATION_PREPARE
    guest_output=') 2>&1'
fi
guest_finish='systemctl poweroff --no-block || poweroff -f'
if [ "$MODE" = media-kernel-tests ] || [ "$FLUTTER_CAMERA_NATIVE" -eq 1 ]; then
    guest_finish='if [ "$status" -eq 0 ]; then systemctl kexec --no-block || poweroff -f; else systemctl poweroff --no-block || poweroff -f; fi'
fi
printf '%s\n' \
    '#!/usr/bin/env bash' \
    'set -euo pipefail' \
    'finish() {' \
    '    status=$?' \
    '    trap - EXIT' \
    '    sync' \
    "    $guest_finish" \
    '    exit "$status"' \
    '}' \
    'report_status() {' \
    '    status=$?' \
    '    trap - EXIT' \
    '    if [ "$status" -eq 0 ]; then' \
    "        echo $guest_report=pass" \
    '    else' \
    "        echo $guest_report=fail status=\$status" \
    '    fi' \
    '    exit "$status"' \
    '}' \
    'trap finish EXIT' \
    'mkdir -p /mnt/rustdesk-verifier-inputs' \
    'mount -L RD_VERIFIER_INPUTS -o ro,nodev,nosuid,noexec /mnt/rustdesk-verifier-inputs' \
    '(' \
    '    trap report_status EXIT' \
    "$guest_invocation" \
    "$guest_output" \
    >"$RUN/seed/user-data"
printf '%s\n' \
    'instance-id: rustdesk-verifier-authority-v1' \
    'local-hostname: rustdesk-verifier-authority' \
    >"$RUN/seed/meta-data"
printf '%s\n' 'version: 2' 'ethernets: {}' >"$RUN/seed/network-config"
(
    cd "$RUN/seed"
    vm_seed_command /usr/bin/xorriso -as mkisofs -quiet -volid CIDATA -joliet -rock \
        -output "$SEED" user-data meta-data network-config
)
/usr/bin/chmod 0400 "$SEED"
[ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$SEED")" = \
  "$HOST_UID:$HOST_GID:400:1" ] \
    || fail 'read-only cloud-init media metadata differs'

exec {KERNEL_FD}<"$KERNEL" || fail 'cannot retain the exact verifier-VM kernel'
exec {INITRD_FD}<"$INITRD" || fail 'cannot retain the exact verifier-VM initramfs'
[ "$(/usr/bin/stat -Lc '%d:%i:%u:%g:%a:%h:%s' -- "/proc/$$/fd/$KERNEL_FD")" = \
  "$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$KERNEL")" ] \
    || fail 'retained kernel descriptor identity differs'
[ "$(/usr/bin/stat -Lc '%d:%i:%u:%g:%a:%h:%s' -- "/proc/$$/fd/$INITRD_FD")" = \
  "$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$INITRD")" ] \
    || fail 'retained initramfs descriptor identity differs'
memory_args=(-m "$VM_MEMORY")
focused_qemu_args=()
if [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
    for engine_role in graph git-metadata sysroots; do
        case "$engine_role" in
            graph) engine_root=$ENGINE_GRAPH_ROOT ;;
            git-metadata) engine_root=$ENGINE_METADATA_ROOT ;;
            sysroots) engine_root=$ENGINE_SYSROOTS_ROOT ;;
        esac
        start_virtiofsd sealed-input "$engine_root" \
            "$(/usr/bin/stat -c '%d:%i' -- "$engine_root")" \
            "$RUN/engine-$engine_role.sock" "$RUN/engine-$engine_role-exporter.log"
        focused_qemu_args+=(
            -chardev "socket,id=engine-$engine_role,path=$RUN/engine-$engine_role.sock"
            -device "vhost-user-fs-pci,chardev=engine-$engine_role,tag=rustdesk-engine-$engine_role,queue-size=1024"
        )
    done
    if [ "$MODE" = linux-flutter-engine-build ]; then
        start_virtiofsd bounded-result "$ARTIFACT_OUTPUT_PARENT" "$ARTIFACT_OUTPUT_PARENT_ID" \
            "$ARTIFACT_VIRTIOFS_SOCKET" "$ARTIFACT_VIRTIOFSD_LOG"
        focused_qemu_args+=(
            -chardev "socket,id=engine-output,path=$ARTIFACT_VIRTIOFS_SOCKET"
            -device 'vhost-user-fs-pci,chardev=engine-output,tag=rustdesk-flutter-engine-output,queue-size=1024'
        )
    fi
    memory_args=(-m "$VM_MEMORY" -object "memory-backend-memfd,id=mem,size=${VM_MEMORY}M,share=on" -numa node,memdev=mem)
    capture_listeners >"$LISTENERS_DURING"
    /usr/bin/comm -13 "$LISTENERS_BEFORE" "$LISTENERS_DURING" >"$NEW_DURING"
    report_listener_delta during "$NEW_DURING"
fi
if [ "$MODE" = hbb-common-fs ] || [ "$MODE" = cpace-recovery-tests ] \
   || [ "$MODE" = linux-pa-authority-tests ] \
   || [ "$MODE" = linux-service-uid-tests ] \
   || [ "$MODE" = linux-systemd-notification-tests ] || [ "$MODE" = linux-ipc-parent-tests ] \
   || [ "$MODE" = android-rust-lifecycle-tests ] \
   || [ "$MODE" = android-rust-target-check ] \
   || [ "$MODE" = apple-conform ] \
   || [ "$MODE" = flutter-model-tests ] \
   || [ "$MODE" = android-owner-tests ] \
   || [ "$MODE" = android-peer-build ] \
   || [ "$MODE" = cm-file-replay ] \
   || [ "$MODE" = android-emulator-boot ] \
   || [ "$MODE" = android-emulator-app ] \
   || [ "$MODE" = android-emulator-runtime ] \
   || [ "$MODE" = flutter-peer-presentation ] \
   || [ "$MODE" = rust-audit ]; then
    start_virtiofsd sealed-input "$SEALED_INPUT_ROOT" \
        "$(/usr/bin/stat -c '%d:%i' -- "$SEALED_INPUT_ROOT")" \
        "$VIRTIOFS_SOCKET" "$VIRTIOFSD_LOG"
    focused_qemu_args=(
        -chardev "socket,id=sealed-input,path=$VIRTIOFS_SOCKET"
        -device "vhost-user-fs-pci,chardev=sealed-input,tag=rustdesk-sealed-inputs,queue-size=1024"
    )
    if [ "$MODE" = flutter-peer-presentation ] \
       && [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        start_virtiofsd sealed-input "$FLUTTER_APP_ENGINE_ROOT" "$FLUTTER_APP_ENGINE_ID" \
            "$RUN/app-engine.sock" "$RUN/app-engine-virtiofsd.log"
        focused_qemu_args+=(
            -chardev "socket,id=app-engine-input,path=$RUN/app-engine.sock"
            -device 'vhost-user-fs-pci,chardev=app-engine-input,tag=rustdesk-linux-flutter-engine-input,queue-size=1024'
        )
        start_virtiofsd sealed-input "$FLUTTER_PEER_CANDIDATE_ROOT" \
            "$(/usr/bin/stat -c '%d:%i' -- "$FLUTTER_PEER_CANDIDATE_ROOT")" \
            "$FLUTTER_CANDIDATE_VIRTIOFS_SOCKET" "$FLUTTER_CANDIDATE_VIRTIOFSD_LOG"
        focused_qemu_args+=(
            -chardev "socket,id=flutter-candidate-input,path=$FLUTTER_CANDIDATE_VIRTIOFS_SOCKET"
            -device "vhost-user-fs-pci,chardev=flutter-candidate-input,tag=rustdesk-flutter-candidate-input,queue-size=1024"
        )
        start_virtiofsd sealed-input "$FLUTTER_PEER_CANDIDATE_PUB_ROOT" \
            "$(/usr/bin/stat -c '%d:%i' -- "$FLUTTER_PEER_CANDIDATE_PUB_ROOT")" \
            "$RUN/flutter-pub-input.sock" "$RUN/flutter-pub-input-virtiofsd.log"
        focused_qemu_args+=(
            -chardev "socket,id=flutter-pub-input,path=$RUN/flutter-pub-input.sock"
            -device 'vhost-user-fs-pci,chardev=flutter-pub-input,tag=rustdesk-flutter-pub-input,queue-size=1024'
        )
    fi
    if [ "$MODE" = flutter-peer-presentation ] && [ "$FLUTTER_APP_BUILD_ONLY" -eq 0 ]; then
        start_virtiofsd sealed-input "$FLUTTER_APP_INPUT_PARENT" "$FLUTTER_APP_INPUT_ID" \
            "$RUN/app-input.sock" "$RUN/app-input-virtiofsd.log"
        focused_qemu_args+=(
            -chardev "socket,id=linux-app-input,path=$RUN/app-input.sock"
            -device 'vhost-user-fs-pci,chardev=linux-app-input,tag=rustdesk-linux-flutter-app-input,queue-size=1024'
        )
        start_virtiofsd bounded-result "$FLUTTER_FAILURE_ROOT" \
            "$(/usr/bin/stat -c '%d:%i' -- "$FLUTTER_FAILURE_ROOT")" \
            "$FLUTTER_FAILURE_VIRTIOFS_SOCKET" "$FLUTTER_FAILURE_VIRTIOFSD_LOG"
        focused_qemu_args+=(
            -chardev "socket,id=flutter-failure-output,path=$FLUTTER_FAILURE_VIRTIOFS_SOCKET"
            -device "vhost-user-fs-pci,chardev=flutter-failure-output,tag=rustdesk-flutter-failure-output,queue-size=1024"
        )
    elif [ "$MODE" = android-emulator-app ] || [ "$MODE" = android-peer-build ] \
         || [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        start_virtiofsd bounded-result "$ARTIFACT_OUTPUT_PARENT" \
            "$ARTIFACT_OUTPUT_PARENT_ID" \
            "$ARTIFACT_VIRTIOFS_SOCKET" "$ARTIFACT_VIRTIOFSD_LOG"
        artifact_output_tag=rustdesk-android-artifact-output
        [ "$FLUTTER_APP_BUILD_ONLY" -eq 0 ] || artifact_output_tag=rustdesk-linux-flutter-app-output
        focused_qemu_args+=(
            -chardev "socket,id=artifact-output,path=$ARTIFACT_VIRTIOFS_SOCKET"
            -device "vhost-user-fs-pci,chardev=artifact-output,tag=$artifact_output_tag,queue-size=1024"
        )
    elif [ "$MODE" = android-emulator-runtime ]; then
        start_virtiofsd sealed-input "$ANDROID_ARTIFACT_INPUT_ROOT" \
            "$ANDROID_ARTIFACT_INPUT_ID" \
            "$ARTIFACT_INPUT_VIRTIOFS_SOCKET" "$ARTIFACT_INPUT_VIRTIOFSD_LOG"
        focused_qemu_args+=(
            -chardev "socket,id=artifact-input,path=$ARTIFACT_INPUT_VIRTIOFS_SOCKET"
            -device "vhost-user-fs-pci,chardev=artifact-input,tag=rustdesk-android-artifact-input,queue-size=1024"
        )
        if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] \
           || [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ] \
           || [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
            start_virtiofsd sealed-input "$ANDROID_PEER_SHARE_ROOT" "$ANDROID_PEER_SHARE_ID" \
                "$RUN/vfs-peer-input.sock" "$RUN/virtiofsd-peer-input.log"
            focused_qemu_args+=(
                -chardev "socket,id=peer-artifact-input,path=$RUN/vfs-peer-input.sock"
                -device "vhost-user-fs-pci,chardev=peer-artifact-input,tag=rustdesk-android-peer-artifact-input,queue-size=1024"
            )
        fi
    fi
    memory_args=(
        -m "$VM_MEMORY"
        -object "memory-backend-memfd,id=mem,size=${VM_MEMORY}M,share=on"
        -numa node,memdev=mem
    )
    capture_listeners >"$LISTENERS_DURING"
    /usr/bin/comm -13 "$LISTENERS_BEFORE" "$LISTENERS_DURING" >"$NEW_DURING"
    report_listener_delta during "$NEW_DURING"
fi
if [ "$MODE" = android-emulator-runtime ] || [ "$MODE" = android-runtime-log-tests ]; then
    start_virtiofsd bounded-result "$ANDROID_FAILURE_ROOT" \
        "$(/usr/bin/stat -c '%d:%i' -- "$ANDROID_FAILURE_ROOT")" \
        "$ANDROID_FAILURE_VIRTIOFS_SOCKET" "$ANDROID_FAILURE_VIRTIOFSD_LOG"
    focused_qemu_args+=(
        -chardev "socket,id=android-failure-output,path=$ANDROID_FAILURE_VIRTIOFS_SOCKET"
        -device 'vhost-user-fs-pci,chardev=android-failure-output,tag=rustdesk-android-runtime-failure,queue-size=1024'
    )
    memory_args=(-m "$VM_MEMORY" -object "memory-backend-memfd,id=mem,size=${VM_MEMORY}M,share=on" -numa node,memdev=mem)
    capture_listeners >"$LISTENERS_DURING"
    /usr/bin/comm -13 "$LISTENERS_BEFORE" "$LISTENERS_DURING" >"$NEW_DURING"
    report_listener_delta during "$NEW_DURING"
fi
vm_started_seconds=$SECONDS
vm_storage_check
# mem-merge: pages that the host merges count as used by this guest, but a later split takes
# memory that no run has reserved.
vm_bound /usr/bin/timeout --signal=TERM --kill-after=10s "$((VM_TIMEOUT_SECONDS + VM_STORAGE_SECONDS))s" \
    /usr/bin/python3 -I -S "$VM_STORAGE_SOURCE" run --memory-mib "$VM_MEMORY" \
    --storage-profile "$VM_STORAGE_PROFILE" \
    --ticket "$VM_TICKET" --run "$RUN" --qmp "$QMP_SOCKET" --qemu \
    /usr/bin/qemu-system-x86_64 \
        -name rustdesk-verifier-authority \
        -machine q35,mem-merge=off \
        -accel kvm \
        -cpu host \
        "${memory_args[@]}" \
        -smp "$VM_CPUS" \
        -no-reboot \
        -no-user-config \
        -nodefaults \
        -display none \
        -parallel none \
        -nic none \
        -kernel "/proc/self/fd/$KERNEL_FD" \
        -initrd "/proc/self/fd/$INITRD_FD" \
        -append "root=UUID=$VERIFIER_VM_ROOT_FILESYSTEM_UUID rw rootfstype=ext4 rootwait console=ttyS0,115200n8 rustdesk.verifier_vm=1 systemd.mask=systemd-networkd-wait-online.service systemd.mask=ssh.service systemd.mask=ssh.socket" \
        -sandbox on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny \
        -pidfile "$QEMU_PIDFILE" \
        -chardev "socket,id=serial0,path=$SERIAL_SOCKET,server=on,wait=on" \
        -device isa-serial,chardev=serial0 \
        -device virtio-serial-pci \
        -chardev "socket,id=output,path=$OUTPUT_SOCKET,server=on,wait=off" \
        -device virtserialport,chardev=output,name=org.rustdesk.verifier-output \
        -qmp "unix:$QMP_SOCKET,server=on,wait=off" \
        "${focused_qemu_args[@]}" \
        -drive "file=$OVERLAY,if=virtio,format=qcow2,cache=none,discard=unmap" \
        -drive "file=$SEED,if=virtio,format=raw,media=cdrom,readonly=on" \
        -drive "file=$PAYLOAD,if=virtio,format=raw,media=cdrom,readonly=on" &
VM_OWNER_PID=$!
VM_OWNER_START="$(process_start_time "$VM_OWNER_PID")" \
    || fail 'cannot record QEMU timeout-owner process identity'

for _ in $(/usr/bin/seq 1 200); do
    [ -S "$SERIAL_SOCKET" ] && [ -s "$QEMU_PIDFILE" ] && break
    kill -0 "$VM_OWNER_PID" 2>/dev/null || fail 'QEMU owner exited before creating private channels'
    /usr/bin/sleep 0.05
done
[ -S "$SERIAL_SOCKET" ] && [ -s "$QEMU_PIDFILE" ] \
    || fail 'QEMU serial channel and process identity did not become ready'
is_exact_vm_owner_process || fail 'QEMU timeout-owner process identity changed'
verify_private_socket "$SERIAL_SOCKET" \
    || fail 'QEMU serial channel is not one current-user-private Unix socket'
[ -f "$QEMU_PIDFILE" ] && [ ! -L "$QEMU_PIDFILE" ] \
    || fail 'QEMU PID record is absent or symlinked'
[ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$QEMU_PIDFILE")" = \
  "$HOST_UID:$HOST_GID:600:1" ] \
    || fail 'QEMU PID record metadata differs'
VM_PID="$(<"$QEMU_PIDFILE")"
[[ "$VM_PID" =~ ^[1-9][0-9]*$ ]] || fail 'QEMU PID file is malformed'
[ "$(/usr/bin/readlink -f "/proc/$VM_PID/exe")" = /usr/bin/qemu-system-x86_64 ] \
    || fail 'QEMU PID does not identify the fixed hypervisor'
VM_START="$(process_start_time "$VM_PID")" || fail 'cannot record QEMU process identity'
for index in "${!VIRTIOFSD_PIDS[@]}"; do
    virtiofsd_pid=${VIRTIOFSD_PIDS[index]}
    virtiofsd_start=${VIRTIOFSD_STARTS[index]}
    virtiofsd_log=${VIRTIOFSD_LOGS[index]}
    virtiofsd_seccomp_ready=0
    for _ in $(/usr/bin/seq 1 1000); do
        if virtiofsd_seccomp_enforced "$virtiofsd_pid" "$virtiofsd_start"; then
            virtiofsd_seccomp_ready=1
            break
        fi
        is_exact_virtiofsd_process "$virtiofsd_pid" "$virtiofsd_start" \
            || { /usr/bin/tail -n 120 "$virtiofsd_log" >&2; fail 'virtiofsd exited during QEMU startup'; }
        /usr/bin/sleep 0.01
    done
    [ "$virtiofsd_seccomp_ready" -eq 1 ] \
        || { /usr/bin/tail -n 120 "$virtiofsd_log" >&2; fail 'virtiofsd did not enforce seccomp after QEMU connected'; }
done

vm_bound /usr/bin/python3 -I -S "$CAPTURE_HELPER" \
    --socket "$SERIAL_SOCKET" --output "$SERIAL_LOG" --max-bytes "$SERIAL_LIMIT" \
    --archive-output "$SERIAL_ARCHIVE" \
    >"$CAPTURE_RECEIPT" &
CAPTURE_PID=$!
CAPTURE_START="$(process_start_time "$CAPTURE_PID")" \
    || fail 'cannot record bounded serial-capture process identity'
for _ in $(/usr/bin/seq 1 200); do
    [ -S "$OUTPUT_SOCKET" ] && break
    is_exact_vm_owner_process || fail 'QEMU owner exited before its output channel'
    /usr/bin/sleep 0.05
done
verify_private_socket "$OUTPUT_SOCKET" \
    || fail 'QEMU output channel is not one current-user-private Unix socket'
vm_bound /usr/bin/python3 -I -S "$CAPTURE_HELPER" \
    --socket "$OUTPUT_SOCKET" --output "$OUTPUT_LOG" --max-bytes "$SERIAL_LIMIT" \
    --archive-output "$OUTPUT_ARCHIVE" --framed-output \
    >"$OUTPUT_CAPTURE_RECEIPT" &
OUTPUT_CAPTURE_PID=$!
OUTPUT_CAPTURE_START="$(process_start_time "$OUTPUT_CAPTURE_PID")" \
    || fail 'cannot record bounded output-capture process identity'
for _ in $(/usr/bin/seq 1 200); do
    [ -S "$QMP_SOCKET" ] && break
    kill -0 "$VM_OWNER_PID" 2>/dev/null || fail 'QEMU owner exited before creating its QMP channel'
    kill -0 "$CAPTURE_PID" 2>/dev/null || fail 'bounded serial capture exited during QEMU startup'
    /usr/bin/sleep 0.05
done
[ -S "$QMP_SOCKET" ] || fail 'QEMU private QMP channel did not become ready'
is_exact_capture_process || fail 'bounded serial-capture process identity changed'
verify_private_socket "$QMP_SOCKET" \
    || fail 'QEMU control channel is not one current-user-private Unix socket'
capture_listeners >"$LISTENERS_DURING"
/usr/bin/comm -13 "$LISTENERS_BEFORE" "$LISTENERS_DURING" >"$NEW_DURING"
report_listener_delta during "$NEW_DURING"
vm_status=0
wait "$VM_OWNER_PID" || vm_status=$?
VM_OWNER_PID=
VM_OWNER_START=
vm_elapsed_seconds=$((SECONDS - vm_started_seconds))
capture_status=0
wait "$CAPTURE_PID" || capture_status=$?
CAPTURE_PID=
CAPTURE_START=
output_capture_status=0
wait "$OUTPUT_CAPTURE_PID" || output_capture_status=$?
OUTPUT_CAPTURE_PID=
OUTPUT_CAPTURE_START=
# The supervisor gave up before it let the guest run.
[ "$vm_status" -ne 75 ] || vm_refuse 75
[ "$vm_status" -eq 0 ] || { tail -n 240 "$SERIAL_LOG" >&2; fail "networkless verifier VM exited with status $vm_status; its output so far is $RUN_ROOT/failed.${RUN##*/run.}/output.log"; }
[ "$capture_status" -eq 0 ] || fail "bounded serial capture exited with status $capture_status"
[ "$output_capture_status" -eq 0 ] \
    || { tail -n 120 "$SERIAL_LOG" >&2; fail "bounded output capture exited with status $output_capture_status"; }
for index in "${!VIRTIOFSD_PIDS[@]}"; do
    virtiofsd_pid=${VIRTIOFSD_PIDS[index]}
    virtiofsd_start=${VIRTIOFSD_STARTS[index]}
    virtiofsd_log=${VIRTIOFSD_LOGS[index]}
    for _ in $(/usr/bin/seq 1 1000); do
        [ -r "/proc/$virtiofsd_pid/stat" ] || break
        [ "$(process_start_time "$virtiofsd_pid" 2>/dev/null)" = "$virtiofsd_start" ] \
            || break
        [ "$(/usr/bin/awk '{ print $3 }' "/proc/$virtiofsd_pid/stat" 2>/dev/null)" != Z ] \
            || break
        is_exact_virtiofsd_process "$virtiofsd_pid" "$virtiofsd_start" \
            || { /usr/bin/tail -n 120 "$virtiofsd_log" >&2; fail 'virtiofsd executable identity changed'; }
        /usr/bin/sleep 0.01
    done
    is_owned_virtiofsd_generation "$virtiofsd_pid" "$virtiofsd_start" \
        && { /usr/bin/tail -n 120 "$virtiofsd_log" >&2; fail 'virtiofsd did not retire after QEMU disconnected'; }
    virtiofsd_status=0
    wait "$virtiofsd_pid" || virtiofsd_status=$?
    [ "$virtiofsd_status" -eq 0 ] \
        || { /usr/bin/tail -n 120 "$virtiofsd_log" >&2; fail "virtiofsd exited with status $virtiofsd_status"; }
done
VIRTIOFSD_PIDS=()
VIRTIOFSD_STARTS=()
serial_bytes=$(/usr/bin/stat -c '%s' -- "$SERIAL_LOG") \
    || fail 'bounded serial size is unavailable'
[ "$serial_bytes" -gt 0 ] && [ "$serial_bytes" -le "$SERIAL_LIMIT" ] \
    || fail 'bounded serial size is outside its limit'
[ -f "$SERIAL_ARCHIVE" ] && [ ! -L "$SERIAL_ARCHIVE" ] \
    && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$SERIAL_ARCHIVE")" = \
         "$HOST_UID:$HOST_GID:600:1:$serial_bytes" ] \
    && /usr/bin/cmp -s -- "$SERIAL_LOG" "$SERIAL_ARCHIVE" \
    || fail 'retained bounded serial archive differs'
serial_sha=$(/usr/bin/sha256sum -- "$SERIAL_ARCHIVE" | /usr/bin/awk '{ print $1 }') \
    || fail 'retained bounded serial digest is unavailable'
/usr/bin/grep -Fxq \
    "bounded-unix-stream-capture: PASS bytes=$serial_bytes archive_sha256=$serial_sha" \
    "$CAPTURE_RECEIPT" \
    || fail 'bounded serial-capture receipt differs'
/usr/bin/printf 'VERIFIER_VM_SERIAL_EVIDENCE=retained path=%s bytes=%s sha256=%s\n' \
    "$SERIAL_ARCHIVE" "$serial_bytes" "$serial_sha"
output_bytes=$(/usr/bin/stat -c '%s' -- "$OUTPUT_LOG")
[ "$output_bytes" -gt 0 ] && [ "$output_bytes" -le "$SERIAL_LIMIT" ] \
    && [ -f "$OUTPUT_ARCHIVE" ] && [ ! -L "$OUTPUT_ARCHIVE" ] \
    && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$OUTPUT_ARCHIVE")" = \
         "$HOST_UID:$HOST_GID:600:1:$output_bytes" ] \
    && /usr/bin/cmp -s -- "$OUTPUT_LOG" "$OUTPUT_ARCHIVE" \
    || fail 'retained guest output differs'
output_sha=$(/usr/bin/sha256sum -- "$OUTPUT_ARCHIVE" | /usr/bin/awk '{ print $1 }')
/usr/bin/grep -Fxq \
    "bounded-unix-stream-capture: PASS bytes=$output_bytes archive_sha256=$output_sha" \
    "$OUTPUT_CAPTURE_RECEIPT" || fail 'bounded output-capture receipt differs'
/usr/bin/printf 'VERIFIER_VM_OUTPUT_EVIDENCE=retained path=%s bytes=%s sha256=%s acknowledgement=durable\n' \
    "$OUTPUT_ARCHIVE" "$output_bytes" "$output_sha"
# Keep boot and second-kernel diagnostics available to their existing gates.
# Workload receipts come from the separately acknowledged output channel.
/usr/bin/cat -- "$SERIAL_LOG" "$OUTPUT_LOG" >"$RUN/results.log"
SERIAL_LOG=$RUN/results.log
if [ -r "/proc/$VM_PID/stat" ] && [ "$(process_start_time "$VM_PID" 2>/dev/null)" = "$VM_START" ]; then
    fail 'exact QEMU process remains after joined VM completion'
fi
capture_final_listeners || fail 'final listener observation failed'
[ "$(/usr/bin/grep -Ec 'VERIFIER_VM_CLOUD_INIT=fail status=[1-9][0-9]*' "$SERIAL_LOG")" -eq 0 ] \
    || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail "guest workload reported failure; its complete output is $OUTPUT_ARCHIVE"; }
reconcile_socket "$SERIAL_SOCKET" || fail 'serial channel cleanup is ambiguous'
reconcile_socket "$OUTPUT_SOCKET" || fail 'output channel cleanup is ambiguous'
reconcile_socket "$QMP_SOCKET" || fail 'QMP channel cleanup is ambiguous'
for socket in "${VIRTIOFS_SOCKETS[@]}"; do
    reconcile_socket "$socket" \
        || fail 'virtiofsd channel cleanup is ambiguous'
done
if [ "$MODE" != media-kernel-tests ]; then
    require_exact_fixed_receipt \
        'VERIFIER_VM_GIT_RUNTIME=pass source=pinned-deb version=2.39.5 root=vm-ephemeral network=none' \
        'authenticated verifier-VM Git runtime marker'
fi
if [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ] \
   || [ "$MODE" = android-emulator-runtime ]; then
    require_exact_fixed_receipt \
        'ANDROID_KVM_DEVICE=ready scope=guest-virtual owner=0:1000 mode=660 rdev=10:232' \
        'guest-local Android KVM device authority'
    require_exact_fixed_receipt \
        'ANDROID_KVM_FOREIGN=refused uid=4001 gid=4001 reason=kernel-access-denied' \
        'foreign-principal Android KVM refusal'
fi
if [ "$MODE" = android-emulator-boot ]; then
    require_exact_fixed_receipt \
        'ANDROID_EMULATOR_KVM_API=pass scope=guest-virtual api=12 vm_create=closed uid=1000 gid=1000' \
        'nonroot container KVM API and VM finality'
    require_exact_fixed_receipt \
        'ANDROID_EMULATOR_KVM_EXECUTION=pass backend=kvm scope=nested-guest vm_fds=1 vcpu_fds=2' \
        'exact emulator KVM VM/vCPU execution evidence'
fi

if [ "$MODE" = debian-systemd-lifecycle ]; then
    /usr/bin/grep -Eq \
        '^.*SYSTEMD_NORMAL_RESTART=pass prior_generation=[0-9a-f-]{36} generation=[0-9a-f-]{36}' \
        "$SERIAL_LOG" \
        || { tail -n 240 "$SERIAL_LOG" >&2; fail 'normal systemd restart marker is absent'; }
    /usr/bin/grep -Eq \
        '^.*SYSTEMD_STOP_START=pass generation=[0-9a-f-]{36}' \
        "$SERIAL_LOG" \
        || { tail -n 240 "$SERIAL_LOG" >&2; fail 'systemd stop/start marker is absent'; }
    /usr/bin/grep -Eq \
        '^.*SYSTEMD_CRASH_RESTART=pass prior_generation=[0-9a-f-]{36} generation=[0-9a-f-]{36} nrestarts=[1-9][0-9]*' \
        "$SERIAL_LOG" \
        || { tail -n 240 "$SERIAL_LOG" >&2; fail 'systemd crash/restart marker is absent'; }
    /usr/bin/grep -Eq \
        '^.*DEBIAN_SYSTEMD_INSTALLED_LIFECYCLE=pass os=debian-12 systemd=252 seat_uid=4001 portable_uid=4000 crash_generation=[0-9a-f-]{36}' \
        "$SERIAL_LOG" \
        || { tail -n 240 "$SERIAL_LOG" >&2; fail 'installed Debian lifecycle marker is absent'; }
    require_exact_fixed_receipt \
        "DEBIAN_RELEASE_ARTIFACT_LIFECYCLE=pass sha256=$LIFECYCLE_ARTIFACT_SHA256 commit=$LIFECYCLE_COMMIT" \
        'exact release-artifact lifecycle marker'
    require_exact_fixed_receipt \
        "VERIFIER_VM_DEBIAN_SYSTEMD_LIFECYCLE=pass artifact_sha256=$LIFECYCLE_ARTIFACT_SHA256 commit=$LIFECYCLE_COMMIT staging_uid=4000 root=refused foreign=refused docker=retired network=none cleanup=joined" \
        'verifier-VM installed-lifecycle marker'
    require_exact_fixed_receipt \
        "VERIFIER_VM_AUTHORITY_SMOKE=pass guest=debian-12 kernel=$VERIFIER_VM_KERNEL_RELEASE direct_boot=on boot_masks=on docker=$VERIFIER_VM_DOCKER_VERSION vm_network=none daemon_bridge=none daemon_forwarding=off daemon_firewall=off lifecycle=installed-debian-artifact" \
        'lifecycle guest authority marker'
elif [ "$MODE" = network-impairment-probe ]; then
    [ "$(/usr/bin/grep -c '^NETWORK_IMPAIRMENT_PREREQUISITES=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'network prerequisite observation is absent or duplicated'
    require_exact_fixed_receipt \
        'NETWORK_IMPAIRMENT_NATIVE_OK delay=observed bypass=observed loss=observed recovery=same-tcp sockets=closed interface=removed queue=removed product=unexecuted' \
        'actual receiver-ingress impairment and TCP recovery'
    require_exact_fixed_receipt \
        'NETWORK_PEER_SCOPE_OK selected=delay-loss-recovery controls=unaffected tcp_directions=2 udp=unaffected sockets=closed interface=removed product=unexecuted' \
        'selected peer impairment with independent control traffic'
    require_exact_fixed_receipt \
        'NETWORK_IMPAIRMENT_PROBE_FINALITY=pass namespace=joined initial_network=preserved product=unexecuted docker=retired cleanup=joined' \
        'network impairment fixture finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' \
        'network impairment-probe cloud-init completion marker'
elif [ "$MODE" = android-execution-probe ]; then
    mapfile -t android_execution_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_EXECUTION_PROBE=observed kernel=$VERIFIER_VM_KERNEL_RELEASE config_sha256=[0-9a-f]{64} cpus=$VM_CPUS virtualization=(vmx|svm|none) kvm=(y|m|n) intel=(y|m|n) amd=(y|m|n) module_files=[0-9] device=(absent|present) access=(unobserved|denied|rw) uid=4000 gid=4000 vm_network=none" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_execution_receipts[@]}" -eq 1 ] \
        || fail 'Android execution observation is absent or duplicated'
    printf '%s\n' "${android_execution_receipts[0]}"
    require_exact_fixed_receipt \
        'ANDROID_EXECUTION_PROBE_FINALITY=pass docker=retired emulator=unexecuted module_loads=none device_changes=none cleanup=joined' \
        'Android execution-probe finality marker'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' \
        'Android execution-probe cloud-init completion marker'
elif [ "$MODE" = android-runtime-log-tests ]; then
    runtime_log_unit_receipt='ANDROID_RUNTIME_PROGRESS_TEST=pass old=buffered new=before-eof diagnostics=filtered cardinality=1 children=joined'
    runtime_log_native_receipt='ANDROID_RUNTIME_DOCKER_LOG=pass cases=3 before_eof=observed normal=joined failure=live-log-bound producer=term-stopped cancel=143 pipeline=joined workspace=removed image=caller-owned'
    runtime_log_stage_receipt='ANDROID_PEER_WARM_STAGE_TEST=pass cases=9 warm_owner=preserved warm_peak=monotone task_owner=fresh missing=refused cardinality=13'
    runtime_file_limit_receipt='ANDROID_PEER_FILE_LIMIT_TEST=pass cases=5 old_limits=2 allocations=admitted ceiling=refused saturated_log=refused inherited=refused cleanup=joined'
    runtime_log_ui_receipt='ANDROID_PEER_UI_FINALITY_TEST=pass cases=5 empty=refused foreign=refused disabled=refused residual=refused observed=required'
    runtime_failure_test_receipt='ANDROID_RUNTIME_FAILURE_LOG_TEST=pass cases=7 bytes=1048576 equality=exact oversized=refused symlink=refused hardlink=refused mode=refused occupied=preserved'
    runtime_serial_test_receipt='VERIFIER_SERIAL_ARCHIVE_TEST=pass cases=4 exact=retained occupied=preserved symlink=refused overflow=bounded'
    runtime_output_test_receipt='VERIFIER_OUTPUT_TRANSPORT_TEST=pass cases=17 bytes=exact chunks=fragmented invalid=refused overflow=bounded ack=confirmed deadline=refused cleanup=joined'
    runtime_failure_fixture=$'ANDROID_PEER_WINDOW_DIAGNOSTIC_BEGIN phase=fixture\nfocus=fixture\nANDROID_PEER_WINDOW_DIAGNOSTIC_END phase=fixture\n'
    runtime_failure_bytes=$(printf '%s' "$runtime_failure_fixture" | /usr/bin/wc -c)
    runtime_failure_sha=$(printf '%s' "$runtime_failure_fixture" | /usr/bin/sha256sum | /usr/bin/cut -d ' ' -f 1)
    runtime_failure_receipt="ANDROID_RUNTIME_FAILURE_EXPORT_VM=pass bytes=$runtime_failure_bytes sha256=$runtime_failure_sha fsync=acknowledged mount=retired uid=1000 gid=1000"
    runtime_log_vm_receipt="ANDROID_RUNTIME_LOG_TESTS_VM=pass cases=3 stage_cases=9 uid=4000 gid=4000 root=refused foreign=refused test_sha256=$(/usr/bin/sha256sum "$SCRIPT_DIR/test-android-runtime-progress.py" | /usr/bin/awk '{ print $1 }') wrapper_sha256=$(/usr/bin/sha256sum "$SCRIPT_DIR/android-emulator-runtime-check.sh" | /usr/bin/awk '{ print $1 }') stage_sha256=$(/usr/bin/sha256sum "$ANDROID_EMULATOR_BOOT_SOURCE" | /usr/bin/awk '{ print $1 }') image=retired docker=retired network=none cleanup=joined"
    require_exact_fixed_receipt "$runtime_log_unit_receipt" 'runtime-log pipe/signal result'
    require_exact_fixed_receipt "$runtime_log_native_receipt" 'native Docker log-lifetime result'
    require_exact_fixed_receipt "$runtime_log_stage_receipt" 'warm/task presentation-stage result'
    require_exact_fixed_receipt "$runtime_file_limit_receipt" 'peer file allocation and exhausted-log refusal'
    require_exact_fixed_receipt "$runtime_log_ui_receipt" 'observable app UI finality result'
    require_exact_fixed_receipt "$runtime_failure_test_receipt" 'bounded failure-log publisher result'
    require_exact_fixed_receipt "$runtime_serial_test_receipt" 'bounded serial archive result'
    require_exact_fixed_receipt "$runtime_output_test_receipt" 'acknowledged guest output result'
    /usr/bin/python3 -I -S - "$OUTPUT_ARCHIVE" <<'PY'
import hashlib
from pathlib import Path
import sys
actual = b''.join(line for line in Path(sys.argv[1]).read_bytes().splitlines(keepends=True)
                  if line.startswith(b'VERIFIER_OUTPUT_BLOCK='))
expected = b''.join((f'VERIFIER_OUTPUT_BLOCK={i:03d}:' + '0123456789abcdef' * 128 + '\n').encode()
                    for i in range(128))
if actual != expected:
    raise SystemExit('actual virtio output blocks are incomplete, reordered or changed')
print(f'VERIFIER_OUTPUT_NATIVE=pass blocks=128 bytes={len(actual)} '
      f'sha256={hashlib.sha256(actual).hexdigest()} shutdown=after-ack archive=exact')
PY
    require_exact_fixed_receipt "$runtime_failure_receipt" 'native acknowledged failure-log export result'
    [ "$(/usr/bin/find "$ANDROID_FAILURE_ROOT" -mindepth 1 -maxdepth 1 -printf '%f\n')" = android-runtime-failure.log ] \
        && [ -f "$ANDROID_FAILURE_ROOT/android-runtime-failure.log" ] \
        && [ ! -L "$ANDROID_FAILURE_ROOT/android-runtime-failure.log" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' "$ANDROID_FAILURE_ROOT/android-runtime-failure.log")" = \
             "$HOST_UID:$HOST_GID:400:1:$runtime_failure_bytes" ] \
        || fail 'retained native failure-log fixture authority differs'
    /usr/bin/cmp "$ANDROID_FAILURE_ROOT/android-runtime-failure.log" <(printf '%s' "$runtime_failure_fixture") \
        || fail 'native failure-log bytes changed across VM shutdown'
    [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$VIRTIOFSD_PACKAGE"):$(/usr/bin/sha256sum "$VIRTIOFSD_PACKAGE")" = \
      "$runtime_failure_package_before" ] || fail 'runtime-log output exporter package changed'
    require_exact_fixed_receipt "$runtime_log_vm_receipt" 'runtime-log source/finality result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'runtime-log cloud-init completion'
    printf '%s\n' "$runtime_log_unit_receipt" "$runtime_log_native_receipt" "$runtime_log_stage_receipt" "$runtime_file_limit_receipt" "$runtime_log_ui_receipt" "$runtime_failure_test_receipt" "$runtime_serial_test_receipt" "$runtime_output_test_receipt" "$runtime_failure_receipt" "$runtime_log_vm_receipt"
elif [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
    engine_prepare_receipt='FLUTTER_ENGINE_PREPARE=pass git=82 cipd=11 metadata=3 sysroots=3 hooks=6 indexes=original pub=path-only network=none engine_build=unexecuted'
    engine_prepare_vm_receipt="FLUTTER_ENGINE_PREPARE_VM=pass commit=$FOCUSED_TEST_COMMIT tree=$FOCUSED_TEST_TREE helper_sha256=$(/usr/bin/sha256sum "$ENGINE_PREPARE_SOURCE" | /usr/bin/awk '{print $1}') runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 inputs=readonly-landlocked vm_network=none container_network=none cleanup=joined"
    require_exact_fixed_receipt 'ENGINE_PREPARE_PRINCIPALS=pass root=refused foreign=refused work=absent' 'engine preparation principal refusals'
    if [ "$ENGINE_COMPOSITOR_ONLY" -eq 1 ]; then
        require_exact_fixed_receipt 'ENGINE_COMPOSITOR_NATIVE=baseline frames=120 allocations=120 updates=0 pixels=pass' 'original native compositor uploads'
        require_exact_fixed_receipt 'ENGINE_COMPOSITOR_NATIVE=pass frames=120 allocations=1 updates=119 pixels=pass resize=pass unrealize=retired rerealize=fresh reentrant=aborted dispose=idempotent upload_refusal=2 retry=pass' 'native compositor pixel and context lifetime'
        require_exact_fixed_receipt 'ENGINE_XVFB_OWNER=joined network=unix-only' 'native display-server ownership'
        require_exact_fixed_receipt "$engine_prepare_vm_receipt" 'compositor source and finality'
        require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'compositor cloud-init completion'
    else
    require_exact_fixed_receipt 'ENGINE_PREPARE_EXTRACTION_TEST=pass cases=10 links=preserved unsafe=refused cleanup=joined' 'native engine extraction cases'
    require_exact_fixed_receipt 'ENGINE_TOOLKIT_INPUT_TEST=pass namespaces=preserved copied_icu=source-bound directory_links=refused traversal=refused duplicates=refused cleanup=joined' 'engine toolkit filesystem cases'
    require_exact_fixed_receipt 'ENGINE_TOOLKIT_GRAPH=pass roles=platform,icu,sky,fonts,shaders,frontend generator=original build=unexecuted' 'original GN toolkit graph'
    require_exact_fixed_receipt 'ENGINE_GTK_WIDGET_LIFETIME=pass backend=x11 mapped=true retained_accessible=unbound destroyed=true' 'real GTK widget lifetime'
    require_exact_fixed_receipt 'ENGINE_ACCESSIBLE_GTK_SCALE=pass scale=1 artifact=same scenarios=complete' 'native GTK geometry at scale 1'
    require_exact_fixed_receipt 'ENGINE_ACCESSIBLE_GTK_SCALE=pass scale=2 artifact=same scenarios=complete' 'native GTK geometry at scale 2'
    require_exact_fixed_receipt 'ENGINE_ACCESSIBLE_WIDGET_GEOMETRY=pass owner=gtk-bound early_binding=closed transforms=full parent_hit_test=consistent invalid=closed hidden=unavailable teardown=revoked' 'bound GTK semantics geometry and teardown'
    require_exact_fixed_receipt 'ENGINE_XVFB_OWNER=joined network=unix-only' 'native display-server ownership'
    require_exact_fixed_receipt 'ENGINE_SETTINGS_NATIVE=baseline unavailable_wrong=3 portal_controls=2 bus=joined' 'original native settings admission failures and controls'
    require_exact_fixed_receipt 'ENGINE_SETTINGS_NATIVE=pass unavailable=3 portal_controls=2 gnome_transitions=6 bus=joined' 'corrected native settings admission and notifications'
    require_exact_fixed_receipt "$engine_prepare_receipt" 'original engine setup hooks'
    require_exact_fixed_receipt "$engine_prepare_vm_receipt" 'engine preparation source/finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'engine preparation cloud-init completion'
    if [ "$MODE" = linux-flutter-engine-build ]; then
        require_exact_fixed_receipt 'ENGINE_ARTIFACT_PUBLICATION_TEST=pass contracts=4 filesystem=real cleanup=joined' 'engine publication filesystem cases'
        mapfile -t engine_artifacts < <(/usr/bin/grep -Eo \
            "FLUTTER_ENGINE_ARTIFACT_PREPARED=pass commit=$FOCUSED_TEST_COMMIT tree=$FOCUSED_TEST_TREE pending=[.]flutter-engine-output-pending-[0-9a-f]{64} sha256=[0-9a-f]{64} manifest_sha256=[0-9a-f]{64} bytes=[1-9][0-9]* files=[1-9][0-9]{0,3} app_execution=unexecuted" "$SERIAL_LOG" || true)
        [ "${#engine_artifacts[@]}" -eq 1 ] || fail 'engine artifact receipt is absent or duplicated'
        require_exact_fixed_receipt "${engine_artifacts[0]}" 'engine artifact build source/digest'
        [[ "${engine_artifacts[0]}" =~ pending=([^[:space:]]+)[[:space:]]sha256=([0-9a-f]{64}) ]] \
            || fail 'engine artifact receipt differs'
        ENGINE_ARTIFACT_PENDING=${BASH_REMATCH[1]}
        ENGINE_ARTIFACT_SHA256=${BASH_REMATCH[2]}
        printf '%s\n' "${engine_artifacts[0]}"
    fi
    printf '%s\n' "$engine_prepare_receipt" "$engine_prepare_vm_receipt"
    fi
elif [ "$MODE" = linux-service-receiver-tests ]; then
    linux_receiver_binary_sha=$(/usr/bin/sha256sum "$ANDROID_PEER_INPUT_ROOT/rustdesk" | /usr/bin/awk '{print $1}')
    linux_receiver_probe_sha=$(/usr/bin/sha256sum "$ANDROID_PEER_INPUT_ROOT/probe_client" | /usr/bin/awk '{print $1}')
    require_exact_fixed_receipt 'verify-linux-service-password-ipc: source checks passed' 'supplementary password IPC source checks'
    if [ "$LINUX_RECEIVER_PROFILE" = owner-access ]; then
        require_exact_fixed_receipt "LINUX_SERVICE_OWNER_ACCESS_NATIVE=pass starts=3 logins=15 sudo=root mount=visible-on-desktop netlink=allowed ipv6=allowed flood=6 suid_dumpable=2 display=found source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout unit=shipped cleanup=joined" 'owner access while another account floods the service'
        require_exact_fixed_receipt 'LINUX_SERVICE_DESKTOP_SESSION=retired logind=actual x11=owned users=removed' 'owned desktop session retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = limiter ]; then
        require_exact_fixed_receipt "LINUX_SERVICE_LIMITER_NATIVE=pass cases=21 logins=9 live_roundtrips=45 eof=12 threshold=10 checkpoints=0,20,40 recovered=64s source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout unit=shipped logind=actual generation=unchanged credential=preserved cleanup=joined" 'installed service limiter recovery'
        require_exact_fixed_receipt 'LINUX_SERVICE_DESKTOP_SESSION=retired logind=actual x11=owned users=removed' 'owned desktop session retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = openrc ]; then
        for generation in 1 2; do
            require_exact_fixed_receipt "LINUX_OPENRC_LOGIN=pass generation=$generation uid=4002 cpace=mutual remote=peer-info probe_sha256=$linux_receiver_probe_sha" 'OpenRC owned service login'
        done
        require_exact_fixed_receipt "LINUX_OPENRC_NATIVE=pass generations=2 restarts=1 stops=1 logins=2 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout manager=openrc script=shipped logind=actual credential=preserved cleanup=joined" 'OpenRC manager lifecycle'
        require_exact_fixed_receipt 'LINUX_SERVICE_DESKTOP_SESSION=retired logind=actual x11=owned users=removed' 'owned desktop session retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = handoff ]; then
        for child_uid in 4001 4003; do
            require_exact_fixed_receipt "LINUX_SERVICE_HANDOFF_LOGIN=pass child_uid=$child_uid client_uid=4002 cpace=mutual remote=peer-info probe_sha256=$linux_receiver_probe_sha" 'Linux session handoff login'
        done
        require_exact_fixed_receipt "LINUX_SERVICE_HANDOFF_NATIVE=pass supervisors=1 children=2 handoffs=1 logins=2 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout unit=shipped logind=actual seats=none credential=preserved cleanup=joined" 'Linux session handoff and desktop retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = parent-death ]; then
        for generation in 1 2; do
            require_exact_fixed_receipt "LINUX_SERVICE_PARENT_DEATH_LOGIN=pass generation=$generation uid=4002 cpace=mutual remote=peer-info probe_sha256=$linux_receiver_probe_sha" 'manual Linux supervisor login'
        done
        require_exact_fixed_receipt "LINUX_SERVICE_PARENT_DEATH_NATIVE=pass generations=2 crashes=1 logins=2 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout manager=absent logind=actual child=supervised signal=supervisor-pidfd cleanup=joined" 'Linux parent-death retirement without service manager'
        require_exact_fixed_receipt 'LINUX_SERVICE_DESKTOP_SESSION=retired logind=actual x11=owned users=removed' 'owned desktop session retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = record-cleanup ]; then
        require_exact_fixed_receipt "LINUX_RECEIVER_CPACE=pass phase=record-cleanup-control uid=4002 server=supervised-child listener=owned key_confirmation=mutual probe_sha256=$linux_receiver_probe_sha" 'installed Linux record cleanup control'
        require_exact_fixed_receipt "LINUX_SERVICE_RECORD_CLEANUP_NATIVE=pass faults=1 post_reap_signals=0 cpace=1 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout trace=actual-syscalls cleanup=joined" 'installed Linux post-reap signal refusal'
        require_exact_fixed_receipt 'LINUX_SERVICE_DESKTOP_SESSION=retired logind=actual x11=owned users=removed' 'owned desktop session retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = stopped-child ]; then
        for phase in stopped-before stopped-recovery; do
            require_exact_fixed_receipt "LINUX_RECEIVER_CPACE=pass phase=$phase uid=4002 server=supervised-child listener=owned key_confirmation=mutual probe_sha256=$linux_receiver_probe_sha" 'installed Linux stopped-child control'
        done
        require_exact_fixed_receipt "LINUX_SERVICE_STOPPED_CHILD_NATIVE=pass generations=2 stopped=1 held=4 restarts=0 cpace=2 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout unit=shipped logind=actual signal=child-pidfd cleanup=joined" 'installed Linux stopped-child retirement'
        require_exact_fixed_receipt 'LINUX_SERVICE_DESKTOP_SESSION=retired logind=actual x11=owned users=removed' 'owned desktop session retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = recovery-refusal ]; then
        for phase in live-no-pidfd generation-pidfd generation-no-pidfd portable-role-pidfd portable-role-no-pidfd; do
            require_exact_fixed_receipt "LINUX_SERVICE_RECOVERY_REFUSAL_CASE=pass case=$phase" 'Linux exact live-record refusal'
        done
        linux_receiver_readiness_sha=$(/usr/bin/sha256sum "$ANDROID_PEER_INPUT_ROOT/smoke_readiness" | /usr/bin/awk '{print $1}')
        require_exact_fixed_receipt "LINUX_RECEIVER_CPACE=pass phase=recovery-control uid=4002 server=supervised-child listener=owned key_confirmation=mutual probe_sha256=$linux_receiver_probe_sha" 'normal installed startup after exact fixture retirement'
        require_exact_fixed_receipt "LINUX_SERVICE_RECOVERY_REFUSAL_NATIVE=pass cases=5 refused=5 actors=2 control=installed-cpace source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha readiness_sha256=$linux_receiver_readiness_sha fixture=debug-live-record namespace=inotify cleanup=joined" 'Linux live-record refusal finality'
        require_exact_fixed_receipt 'LINUX_SERVICE_DESKTOP_SESSION=retired logind=actual x11=owned users=removed' 'owned desktop session retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = child-crash ]; then
        for phase in before recovered; do
            require_exact_fixed_receipt "LINUX_SERVICE_CHILD_CRASH_LOGIN=pass phase=$phase uid=4002 cpace=mutual remote=peer-info probe_sha256=$linux_receiver_probe_sha" 'installed Linux child crash recovery login'
        done
        require_exact_fixed_receipt "LINUX_SERVICE_CHILD_CRASH_NATIVE=pass supervisors=1 children=2 crashes=1 restarts=0 logins=2 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout unit=shipped logind=actual child=supervised signal=child-pidfd cleanup=joined" 'installed Linux automatic child recovery'
        require_exact_fixed_receipt 'LINUX_SERVICE_DESKTOP_SESSION=retired logind=actual x11=owned users=removed' 'owned desktop session retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = crash ]; then
        for phase in before recovered; do
            require_exact_fixed_receipt "LINUX_SERVICE_CRASH_LOGIN=pass phase=$phase uid=4002 cpace=mutual remote=peer-info probe_sha256=$linux_receiver_probe_sha" 'installed Linux crash recovery login'
        done
        require_exact_fixed_receipt "LINUX_SERVICE_CRASH_NATIVE=pass generations=2 crashes=1 restarts=1 logins=2 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout unit=shipped logind=actual child=supervised signal=supervisor-pidfd cleanup=joined" 'installed Linux automatic crash recovery'
        require_exact_fixed_receipt 'LINUX_SERVICE_DESKTOP_SESSION=retired logind=actual x11=owned users=removed' 'owned desktop session retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = desktop-exclusive ]; then
        for phase in exclusive-first exclusive-restart; do
            require_exact_fixed_receipt "LINUX_SERVICE_DESKTOP_EXCLUSIVE_CASE=pass phase=$phase" 'installed Linux desktop supervisor ownership'
            require_exact_fixed_receipt "LINUX_RECEIVER_CPACE=pass phase=$phase uid=4002 server=supervised-child listener=owned key_confirmation=mutual probe_sha256=$linux_receiver_probe_sha" 'desktop ownership network readiness'
        done
        require_exact_fixed_receipt "LINUX_SERVICE_DESKTOP_EXCLUSIVE_NATIVE=pass generations=2 duplicates=6 refused=6 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha fixture=installed-layout unit=shipped legacy=unchanged cleanup=joined logind=actual child=supervised logins=2 probe_sha256=$linux_receiver_probe_sha" 'installed Linux desktop supervisor finality'
        require_exact_fixed_receipt 'LINUX_SERVICE_DESKTOP_SESSION=retired logind=actual x11=owned users=removed' 'owned desktop session retirement'
    elif [ "$LINUX_RECEIVER_PROFILE" = exclusive ]; then
        for phase in exclusive-first exclusive-restart; do
            require_exact_fixed_receipt "LINUX_SERVICE_EXCLUSIVE_CASE=pass phase=$phase" 'installed Linux exclusive supervisor ownership'
        done
        require_exact_fixed_receipt "LINUX_SERVICE_EXCLUSIVE_NATIVE=pass generations=2 duplicates=6 refused=6 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha fixture=installed-layout unit=shipped legacy=unchanged cleanup=joined" 'installed Linux exclusive supervisor finality'
    elif [ "$LINUX_RECEIVER_PROFILE" = collision ]; then
        for endpoint in service password credential; do
            for kind in file fifo directory symlink; do
                for phase in "$kind-$endpoint" "recovered-$kind-$endpoint"; do
                    require_exact_fixed_receipt "LINUX_SERVICE_COLLISION_CASE=pass phase=$phase" 'installed Linux non-socket IPC preservation and recovery'
                done
            done
        done
        require_exact_fixed_receipt "LINUX_SERVICE_COLLISION_NATIVE=pass cases=24 refusals=12 starts=12 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha fixture=installed-layout unit=shipped legacy=unchanged cleanup=joined" 'installed Linux non-socket IPC finality'
    elif [ "$LINUX_RECEIVER_PROFILE" = incumbent ]; then
        for phase in live-service recovered-service live-password recovered-password live-credential recovered-credential; do
            require_exact_fixed_receipt "LINUX_SERVICE_INCUMBENT_CASE=pass phase=$phase" 'installed Linux live IPC preservation and recovery'
        done
        require_exact_fixed_receipt "LINUX_SERVICE_INCUMBENT_NATIVE=pass cases=6 refusals=3 starts=3 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha fixture=installed-layout unit=shipped legacy=unchanged cleanup=joined" 'installed Linux incumbent finality'
    elif [ "$LINUX_RECEIVER_PROFILE" = startup ]; then
        for phase in foreign-owner symlink fresh restart; do
            require_exact_fixed_receipt "LINUX_SERVICE_STARTUP_CASE=pass phase=$phase" 'installed Linux service namespace startup'
        done
        require_exact_fixed_receipt "LINUX_SERVICE_STARTUP_NATIVE=pass cases=4 refusals=2 starts=2 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha fixture=installed-layout unit=shipped legacy=unchanged cleanup=joined" 'installed Linux startup finality'
    elif [ "$LINUX_RECEIVER_PROFILE" = committed-requester-exit ]; then
        for phase in root-applied committed-requester-exit committed-exit-restart admin-applied; do
            require_exact_fixed_receipt "LINUX_RECEIVER_CPACE=pass phase=$phase uid=4002 server=supervised-child listener=owned key_confirmation=mutual probe_sha256=$linux_receiver_probe_sha" 'installed credential use after requester exit'
        done
        for phase in committed-requester-exit committed-exit-restart; do
            require_exact_fixed_receipt "LINUX_RECEIVER_STALE=pass phase=$phase uid=4002 server=supervised-child listener=owned rejection=confirmation-mismatch journal=invocation-cursor-bound probe_sha256=$linux_receiver_probe_sha" 'obsolete credential refusal after requester exit'
        done
        require_exact_fixed_receipt 'LINUX_RECEIVER_COMMITTED_EXIT=pass uid=4001 administrator_uid=4003 authentication=polkit-pam durable=changed child=kernel-stopped requester=pidfd-SIGKILL-reaped cleanup=agent-client-joined' 'exact requester exit after administrator commit'
        require_exact_fixed_receipt 'LINUX_RECEIVER_COMMITTED_EXIT_CONVERGENCE=pass requester=exited-reaped child=same-generation credential=new-value durable=preserved' 'requester-independent same-child convergence'
        require_exact_fixed_receipt 'LINUX_RECEIVER_COMMITTED_EXIT_RESTART=pass generation=fresh credential=preserved new=accepted old=refused' 'requester-independent credential persistence'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN=pass uid=4001 administrator_uid=4003 subject=pid-start-bound authentication=polkit-pam policy=shipped durable=changed listener=owned cleanup=agent-client-joined' 'administrator mutation after requester loss'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN_FRESH=pass uid=4001 authentication=required result=denied durable=unchanged listener=owned' 'fresh administrator refusal after requester loss'
        require_exact_fixed_receipt "LINUX_SERVICE_COMMITTED_EXIT_NATIVE=pass cpace=4 stale_refusals=2 admitted_exits=1 restarts=1 admin_grants=2 fresh_refusals=1 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout polkit=actual logind=actual child=supervised cleanup=joined" 'installed committed requester exit profile'
    elif [ "$LINUX_RECEIVER_PROFILE" = authorization-timeout ]; then
        for phase in root-applied authorization-pending-root authorization-timeout-recovery admin-applied; do
            require_exact_fixed_receipt "LINUX_RECEIVER_CPACE=pass phase=$phase uid=4002 server=supervised-child listener=owned key_confirmation=mutual probe_sha256=$linux_receiver_probe_sha" 'installed Linux authorization-timeout credential use'
        done
        require_exact_fixed_receipt 'LINUX_RECEIVER_AUTHORIZATION_PARALLEL=pass root=Applied helper=kernel-stopped requester=pending child=retained listener=owned' 'installed Linux parallel root mutation during blocked authorization'
        require_exact_fixed_receipt 'LINUX_RECEIVER_AUTHORIZATION_TIMEOUT=pass uid=4001 prompt=actual password=withheld helper=kernel-stopped deadline=120 cli=explicit-denial helper_cleanup=service-reaped parallel_root=Applied durable=root-value child=retained listener=owned cleanup=agent-client-joined' 'installed Linux authorization deadline and exact helper reaping'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN=pass uid=4001 administrator_uid=4003 subject=pid-start-bound authentication=polkit-pam policy=shipped durable=changed listener=owned cleanup=agent-client-joined' 'installed Linux administrator authentication after timeout'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN_FRESH=pass uid=4001 authentication=required result=denied durable=unchanged listener=owned' 'installed Linux fresh administrator refusal after timeout'
        require_exact_fixed_receipt "LINUX_SERVICE_AUTHORIZATION_NATIVE=pass cases=4 cpace=4 timeouts=1 root_grants=2 admin_grants=1 fresh_refusals=1 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout polkit=actual logind=actual child=supervised cleanup=joined" 'installed Linux authorization-timeout profile'
    elif [ "$LINUX_RECEIVER_PROFILE" = network-drain ]; then
        for phase in root-applied network-drain-recovery admin-applied; do
            require_exact_fixed_receipt "LINUX_RECEIVER_CPACE=pass phase=$phase uid=4002 server=supervised-child listener=owned key_confirmation=mutual probe_sha256=$linux_receiver_probe_sha" 'installed Linux network-drain credential use'
        done
        require_exact_fixed_receipt "LINUX_RECEIVER_NETWORK_SHUTDOWN=pass peers=prekey,keyed-prelogin close_reason=decrypted eof=receiver-originated deadline=8 unit=clean process=exact-reaped durable=unchanged cleanup=probe-joined probe_sha256=$linux_receiver_probe_sha" 'installed Linux ordinary network shutdown'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN=pass uid=4001 administrator_uid=4003 subject=pid-start-bound authentication=polkit-pam policy=shipped durable=changed listener=owned cleanup=agent-client-joined' 'installed Linux administrator authentication after network drain'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN_FRESH=pass uid=4001 authentication=required result=denied durable=unchanged listener=owned' 'installed Linux fresh administrator refusal after network drain'
        require_exact_fixed_receipt "LINUX_SERVICE_NETWORK_NATIVE=pass cases=4 cpace=3 network_drains=1 admin_grants=1 fresh_refusals=1 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout polkit=actual logind=actual child=supervised cleanup=joined" 'installed Linux network-drain profile'
    elif [ "$LINUX_RECEIVER_PROFILE" = convergence-failure ]; then
        for phase in root-applied convergence-failure-recovery admin-applied; do
            require_exact_fixed_receipt "LINUX_RECEIVER_CPACE=pass phase=$phase uid=4002 server=supervised-child listener=owned key_confirmation=mutual probe_sha256=$linux_receiver_probe_sha" 'installed Linux convergence-failure credential use'
        done
        require_exact_fixed_receipt "LINUX_RECEIVER_STALE=pass phase=convergence-failure-recovery uid=4002 server=supervised-child listener=owned rejection=confirmation-mismatch journal=invocation-cursor-bound probe_sha256=$linux_receiver_probe_sha" 'installed Linux convergence-failure obsolete credential refusal'
        require_exact_fixed_receipt 'LINUX_RECEIVER_CONVERGENCE_FAILURE=pass uid=0 durable=changed-before-stop child=kernel-stopped shutdown=supervisor-only recovery_window=600 cli=explicit-uncertainty supervisor=SIGABRT old_child=reaped old_listener=absent restart=automatic-once durable=retained cleanup=client-joined' 'installed Linux unresolved credential authority failure and automatic recovery'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN=pass uid=4001 administrator_uid=4003 subject=pid-start-bound authentication=polkit-pam policy=shipped durable=changed listener=owned cleanup=agent-client-joined' 'installed Linux administrator authentication after failed convergence'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN_FRESH=pass uid=4001 authentication=required result=denied durable=unchanged listener=owned' 'installed Linux fresh administrator refusal after failed convergence'
        require_exact_fixed_receipt "LINUX_SERVICE_CONVERGENCE_NATIVE=pass cases=4 cpace=3 stale_refusals=1 convergence_failures=1 admin_grants=1 fresh_refusals=1 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout polkit=actual logind=actual child=supervised cleanup=joined" 'installed Linux convergence-failure integration profile'
    elif [ "$LINUX_RECEIVER_PROFILE" = notification-failure ]; then
        for phase in root-applied notification-failure-recovery admin-applied; do
            require_exact_fixed_receipt "LINUX_RECEIVER_CPACE=pass phase=$phase uid=4002 server=supervised-child listener=owned key_confirmation=mutual probe_sha256=$linux_receiver_probe_sha" 'installed Linux notification-failure credential use'
        done
        require_exact_fixed_receipt "LINUX_RECEIVER_STALE=pass phase=notification-failure-recovery uid=4002 server=supervised-child listener=owned rejection=confirmation-mismatch journal=invocation-cursor-bound probe_sha256=$linux_receiver_probe_sha" 'installed Linux notification-failure obsolete credential refusal'
        require_exact_fixed_receipt 'LINUX_RECEIVER_NOTIFICATION_FAILURE=pass uid=0 fault=same-socket-SHUT_WR errno=EPIPE durable=changed-before-stop child=ptrace-held shutdown=systemctl timeout=30 cli=explicit-uncertainty supervisor=SIGKILL old_child=reaped old_listener=absent unit=timeout cgroup=absent durable=retained cleanup=client-joined' 'installed Linux notification channel failure and manager timeout'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN=pass uid=4001 administrator_uid=4003 subject=pid-start-bound authentication=polkit-pam policy=shipped durable=changed listener=owned cleanup=agent-client-joined' 'installed Linux administrator authentication after manager timeout'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN_FRESH=pass uid=4001 authentication=required result=denied durable=unchanged listener=owned' 'installed Linux fresh administrator refusal after manager timeout'
        require_exact_fixed_receipt "LINUX_SERVICE_NOTIFICATION_NATIVE=pass cases=4 cpace=3 stale_refusals=1 notification_failures=1 admin_grants=1 fresh_refusals=1 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout polkit=actual logind=actual child=supervised cleanup=joined" 'installed Linux notification-failure integration profile'
    else
        for phase in root-applied root-reapplied root-reapplied-after-refusal restart restart-after-refusal race-before-keys-recovery race-before-login-recovery requester-exit-recovery session-close-recovery admin-denied-recovery agent-exit-recovery supervisor-shutdown-recovery admitted-shutdown-recovery unit-stop-recovery admin-applied; do
            require_exact_fixed_receipt "LINUX_RECEIVER_CPACE=pass phase=$phase uid=4002 server=supervised-child listener=owned key_confirmation=mutual probe_sha256=$linux_receiver_probe_sha" 'installed Linux receiver CPace credential use'
        done
        for phase in root-reapplied restart admitted-shutdown-recovery unit-stop-recovery; do
            require_exact_fixed_receipt "LINUX_RECEIVER_STALE=pass phase=$phase uid=4002 server=supervised-child listener=owned rejection=confirmation-mismatch journal=invocation-cursor-bound probe_sha256=$linux_receiver_probe_sha" 'installed Linux receiver obsolete credential refusal'
        done
        require_exact_fixed_receipt "LINUX_RECEIVER_PROXY_CONTROL=pass uid=4002 server=supervised-child transcript=unmodified postkey=decrypted-test-delay cleanup=joined probe_sha256=$linux_receiver_probe_sha" 'installed Linux receiver transparent-proxy control'
        require_exact_fixed_receipt "LINUX_RECEIVER_RACE=pass phase=before-keys uid=4002 server=supervised-child transcript=old-confirmed durable=changed listener=owned rejection=no-keyed-stream cleanup=joined probe_sha256=$linux_receiver_probe_sha" 'installed Linux receiver credential race before key installation'
        require_exact_fixed_receipt "LINUX_RECEIVER_RACE=pass phase=before-login uid=4002 server=supervised-child transcript=old-confirmed durable=changed listener=owned rejection=generation-login-error cleanup=joined probe_sha256=$linux_receiver_probe_sha" 'installed Linux receiver credential race before login authority'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN=pass uid=4001 administrator_uid=4003 subject=pid-start-bound authentication=polkit-pam policy=shipped durable=changed listener=owned cleanup=agent-client-joined' 'installed Linux receiver real administrator authentication'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN_DENIED=pass uid=4001 administrator_uid=4003 password=incorrect authentication=failed pkcheck=exit1 helper=reaped agent=alive-before-cleanup durable=unchanged listener=owned cleanup=agent-client-joined' 'installed Linux receiver incorrect administrator password'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMIN_FRESH=pass uid=4001 authentication=required result=denied durable=unchanged listener=owned' 'installed Linux receiver administrator authorization is not cached'
        require_exact_fixed_receipt 'LINUX_RECEIVER_REQUESTER_EXIT=pass uid=4001 prompt=actual password=withheld helper=service-reaped agent=alive-before-cleanup durable=unchanged listener=owned cleanup=agent-client-joined' 'installed Linux receiver abandoned administrator authorization'
        require_exact_fixed_receipt 'LINUX_RECEIVER_AGENT_EXIT=pass uid=4001 prompt=actual password=withheld agent=group-killed requester=alive-before-loss cli=explicit-denial pkcheck=exit1 helper=service-reaped durable=unchanged listener=owned cleanup=agent-client-joined' 'installed Linux receiver lost authentication agent'
        require_exact_fixed_receipt 'LINUX_RECEIVER_SUPERVISOR_SHUTDOWN=pass uid=4001 prompt=actual password=withheld signal=supervisor-only cli=explicit-denial helper=reaped child=reaped supervisor=clean-exit unit=inactive cgroup=absent durable=unchanged cleanup=agent-client-joined' 'installed Linux receiver pending authorization during supervisor shutdown'
        require_exact_fixed_receipt 'LINUX_RECEIVER_ADMITTED_SHUTDOWN=pass uid=0 durable=changed-before-stop child=kernel-stopped shutdown=supervisor-only admitted=retained resume=pidfd cli=Applied supervisor=clean-exit unit=inactive cgroup=absent durable=retained cleanup=client-joined' 'installed Linux receiver admitted credential convergence during supervisor shutdown'
        require_exact_fixed_receipt 'LINUX_RECEIVER_UNIT_STOP_SHUTDOWN=pass uid=0 durable=changed-before-stop child=kernel-stopped shutdown=systemctl admitted=retained resume=ptrace-detach cli=Applied supervisor=clean-exit unit=inactive cgroup=absent durable=retained cleanup=client-joined' 'installed Linux receiver admitted work beyond the normal manager stop timeout'
        require_exact_fixed_receipt 'LINUX_RECEIVER_SESSION_REVOKED=pass uid=4001 session=closing requester=alive authentication=polkit-pam authorization=fresh-denied durable=unchanged supervisor=retained helper=reaped cleanup=agent-client-joined' 'installed Linux receiver administrator grant after session revocation'
        require_exact_fixed_receipt "LINUX_RECEIVER_FILE=pass peers=3 cm_uid=4001 cross_uid=4002 prelogin=refused committed_files=4 premature=refused short=refused peer_error=reported cancel=retired owner_loss=retired reconnect=committed coordination=empty probe_sha256=$linux_receiver_probe_sha" 'installed Linux file transactions and receiver principal'
        require_exact_fixed_receipt 'LINUX_RECEIVER_FILE_CM_RETIRED=pass process=exited-reaped cgroup=absent' 'installed Linux file helper retirement'
        require_exact_fixed_receipt "LINUX_RECEIVER_DOWNLOAD=pass peers=2 unreadable=one-error unsupported=7 source_swap=after-enumeration prefix_bytes=150001 second_file=one-error false_done=absent successful_reads=2 bytes_each=150001 done=once barriers=passed sources=preserved probe_sha256=$linux_receiver_probe_sha" 'installed Linux download refusal and recovery'
        require_exact_fixed_receipt "LINUX_SERVICE_RECEIVER_NATIVE=pass cases=17 cpace=15 file_peers=5 stale_refusals=4 races=2 proxy_control=1 admin_grants=1 admin_failures=1 fresh_refusals=1 requester_exits=1 agent_exits=1 supervisor_shutdowns=1 admitted_shutdowns=1 unit_stops=1 session_revocations=1 source=$ANDROID_RUNTIME_PEER_COMMIT binary_sha256=$linux_receiver_binary_sha probe_sha256=$linux_receiver_probe_sha fixture=installed-layout polkit=actual logind=actual child=supervised cleanup=joined" 'installed Linux receiver behavior'
    fi
    require_exact_fixed_receipt "LINUX_SERVICE_RECEIVER_VM=pass harness=$FOCUSED_TEST_COMMIT manifest=$ANDROID_RUNTIME_PEER_MANIFEST_SHA256 source=readonly network=none docker=retired cleanup=joined" 'installed Linux receiver fixture finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'installed Linux receiver guest completion'
elif [ "$MODE" = libyuv-port-tests ]; then
    libyuv_port_result="$(/usr/bin/grep -Eo 'libyuv port: ok functions=[0-9]+ identical_shapes=[0-9]+ overflows_before=[0-9]+ overflows_after=0 null_writes_before=4 null_writes_after=0 arch=x64' "$SERIAL_LOG")" \
        && [ "$(/usr/bin/wc -l <<<"$libyuv_port_result")" -eq 1 ] \
        || fail 'patched libyuv port result is absent or duplicated'
    libyuv_port_compiler="$(/usr/bin/grep -Eo 'LIBYUV_PORT_COMPILER=g[+][+]-8 [[:print:]]+' "$SERIAL_LOG")" \
        && [ "$(/usr/bin/wc -l <<<"$libyuv_port_compiler")" -eq 1 ] \
        || fail 'libyuv port compiler identity is absent or duplicated'
    libyuv_port_cpu="$(/usr/bin/grep -Eo 'LIBYUV_PORT_TESTS_VM=pass uid=4000 gid=4000 caps=none nnp=yes image=sha256:[0-9a-f]{64} avx2=(yes|no) avx512bw=(yes|no) source=readonly network=none docker=retired scratch=retired cleanup=joined' "$SERIAL_LOG")" \
        && [ "$(/usr/bin/wc -l <<<"$libyuv_port_cpu")" -eq 1 ] \
        && [[ "$libyuv_port_cpu" == *" image=$DEB_BUILDER_CONFIG_ID "* ]] \
        || fail 'libyuv port guest finality is absent or duplicated'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'libyuv port guest completion'
elif [ "$MODE" = linux-launcher-tests ]; then
    require_exact_fixed_receipt 'LINUX_LAUNCHER_TESTS=pass cases=8 baseline_sigpipe=3 corrected_epipe=3 healthy=2 library=fixture gui=unexecuted' 'native Linux launcher behavior'
    require_exact_fixed_receipt "LINUX_LAUNCHER_TESTS_VM=pass uid=4000 gid=4000 caps=none nnp=yes image=$DEV_CHECK_IMAGE_CONFIG_ID source=readonly network=none docker=retired scratch=retired cleanup=joined" 'native Linux launcher finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'native Linux launcher guest completion'
elif [ "$MODE" = debian-package-tests ]; then
    debian_package_receipt="DEBIAN_PACKAGE_TESTS_VM=pass uid=4000 gid=4000 caps=none nnp=yes image=$DEV_CHECK_IMAGE_CONFIG_ID generator_sha256=$(/usr/bin/sha256sum "$DEBIAN_CONTROL_SOURCE" | /usr/bin/awk '{print $1}') checker_sha256=$(/usr/bin/sha256sum "$DEBIAN_PACKAGE_AUTHORITY_SOURCE" | /usr/bin/awk '{print $1}') source=readonly network=none docker=retired scratch=retired cleanup=joined"
    require_exact_fixed_receipt 'ok  Debian package archive and production-finalizer self-tests passed' 'compiled Debian archive integration result'
    require_exact_fixed_receipt "$debian_package_receipt" 'compiled Debian package test finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Debian package guest completion'
    printf '%s\n' "$debian_package_receipt"
elif [ "$MODE" = debian-maintainer-tests ]; then
    require_exact_fixed_receipt 'DEBIAN_UPDATE_NATIVE=pass hardened.6=service-down documented-way=ok dpkg=ok apt=ok unconfigured=finished killed=old-goes-on hangup=service-up power-cut=new-runs programs=actual product=unexecuted' 'updates from the RustDesk terminal'
    require_exact_fixed_receipt 'DEBIAN_UNIT_MOUNT_NATIVE=pass former=hidden shipped=visible sudo=root systemd=actual' 'mounts of the shipped unit on the desktop'
    require_exact_fixed_receipt 'DEBIAN_MAINTAINER_NATIVE=pass baseline=disabled-state-lost candidate=disabled-state-preserved remove-purge=ok deconfigure=ok tools=actual package=fixture service=oneshot product=unexecuted' 'Debian maintainer native regression'
    require_exact_fixed_receipt "DEBIAN_MAINTAINER_VM=pass fixture_sha256=$(/usr/bin/sha256sum "$SCRIPT_DIR/test-debian-maintainer-native.py" | /usr/bin/awk '{print $1}') prerm_sha256=$(/usr/bin/sha256sum "$REPO_ROOT/res/DEBIAN/prerm" | /usr/bin/awk '{print $1}') source=readonly network=none docker=retired cleanup=joined" 'Debian maintainer finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Debian maintainer guest completion'
elif [ "$MODE" = debian-elf-role-tests ]; then
    require_exact_fixed_receipt \
        'DEBIAN_ELF_ROLES=pass cases=9 packages=2 gate=elf-partition old-pie=accepted current-pie=refused native-dlopen=refused shared-call=pass runners=types-metadata entry=valid-exit0-invalid-SIGSEGV product=unexecuted cleanup=joined' \
        'Debian ELF roles and exact historical/native loader comparison'
    debian_elf_vm_receipt="DEBIAN_ELF_ROLE_TESTS_VM=pass uid=4000 gid=4000 caps=none nnp=yes checker_sha256=$(/usr/bin/sha256sum "$DEBIAN_PACKAGE_AUTHORITY_SOURCE" | /usr/bin/awk '{print $1}') baseline_sha256=1da47d4ea90bc8901a92c4cc7ef4bf6a94a7f1b1dc6f1127e7429ca0ea2b49c0 source=readonly network=none docker=retired scratch=retired cleanup=joined"
    require_exact_fixed_receipt "$debian_elf_vm_receipt" 'Debian ELF fixture authority and finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Debian ELF cloud-init completion'
    printf '%s\n' "$debian_elf_vm_receipt"
elif [ "$MODE" = debian-polkit-tests ]; then
    debian_polkit_receipt='DEBIAN_POLKIT_DEPENDENCY=pass cases=7 generator=production artifacts=actual-deb policy=standalone-depends receiver=unexecuted'
    debian_polkit_vm_receipt="DEBIAN_POLKIT_TESTS_VM=pass uid=4000 gid=4000 caps=none nnp=yes generator_sha256=$(/usr/bin/sha256sum "$DEBIAN_CONTROL_SOURCE" | /usr/bin/awk '{print $1}') checker_sha256=$(/usr/bin/sha256sum "$DEBIAN_PACKAGE_AUTHORITY_SOURCE" | /usr/bin/awk '{print $1}') source=readonly network=none docker=retired scratch=retired cleanup=joined"
    require_exact_fixed_receipt "$debian_polkit_receipt" 'Debian authorization dependency behavior'
    require_exact_fixed_receipt "$debian_polkit_vm_receipt" 'Debian authorization dependency execution and finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Debian authorization dependency guest completion'
    printf '%s\n' "$debian_polkit_receipt" "$debian_polkit_vm_receipt"
elif [ "$MODE" = media-kernel-tests ]; then
    require_exact_fixed_receipt "MEDIA_KERNEL_FIXTURE=pass source=$FOCUSED_TEST_COMMIT generations=2 principal=4000:4000 root-foreign=refused module=retired product=unexecuted" 'native media kernel lifecycle'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'media kernel preparation'
    /usr/bin/python3 -I -S - "$SERIAL_LOG" "$FOCUSED_TEST_COMMIT" "$MEDIA_BOOT_SOURCE" "$MEDIA_GUEST_SOURCE" \
        "$SHA256_VERIFIER_MEDIA_KERNEL" "$SIZE_VERIFIER_MEDIA_KERNEL" "$MEDIA_NOKHWA" <<'PY'
import hashlib,json,re,sys
from pathlib import Path
raw=Path(sys.argv[1]).read_bytes()
assert b'MEDIA_KERNEL_FAILURE=' not in raw
def record(prefix):
    found=re.findall(prefix+rb'=(\{[^\r\n]+\})\r?\n',raw)
    assert len(found)==1, (prefix,len(found))
    return json.loads(found[0])
prepared=record(b'MEDIA_BOOT_PREPARED'); result=record(b'MEDIA_KERNEL_RESULT')
assert prepared['source_commit']==result['source_commit']==sys.argv[2]
assert prepared['kernel']=={'bytes':int(sys.argv[6]),'sha256':sys.argv[5]}
assert prepared['same_guest_initrd_equality'] is True and prepared['module_count']==4022
assert prepared['boot_id']==result['previous_boot_id'] and prepared['boot_id']!=result['boot_id']
assert prepared['kernel_release']==result['kernel_release']=='6.1.0-50-amd64'
assert result['module_retired'] is True and result['root_foreign_probe_refused'] is True
assert result['product_executed'] is False and len(result['captures'])==2
if sys.argv[7]=='1':
    supplier=result['nokhwa']
    assert supplier['supplier_executed'] is True and supplier['rustdesk_product_executed'] is False
    for key in ('root_foreign_probe_refused','compiler_container_retired','daemon_joined','compile_network_canary_refused'):
        assert supplier[key] is True
    assert supplier['rustdesk_camera_module_executed'] is True
    capture,product,retained,reuse,product_reuse,ownership,product_zero,timeout=supplier['scenarios']
    assert capture['scenario']=='capture' and capture['indices']==[2]
    assert capture['device_handles_retired'] is True and len(set(capture['sample']['frame_sha256']))>=2
    assert product['scenario']=='product-nonzero' and product['device_handles_retired'] is True
    assert (product['advertised_ordinal'],product['native_index'])==(0,2)
    assert product['overlapping_login_shared'] is True
    assert product_zero['scenario']=='product-zero-control' and product_zero['native_index']==0
    assert product_zero['device_handles_retired'] is True
    assert retained['scenario']=='two-retained' and retained['device_handles_retired'] is True
    assert len(set(retained['retained_rdevs']))==2
    assert reuse['result']['scenario']=='reuse' and reuse['result']['device_handles_retired'] is True
    assert reuse['result']['retained_rdevs']==sorted([reuse['readiness']['original_rdev'],reuse['readiness']['replacement_rdev']])
    assert reuse['result']['current_node_rdev']==reuse['readiness']['replacement_rdev']
    assert reuse['readiness']['original_rdev']!=reuse['readiness']['replacement_rdev']
    assert ownership['scenario']=='stream-ownership' and ownership['device_handles_retired'] is True
    assert ownership['competing_error']
    assert product_reuse['result']['scenario']=='product-reuse'
    for key in ('device_handles_retired','metadata_preserved','generations_distinct','overlapping_login_shared','retired_capture_refused'):
        assert product_reuse['result'][key] is True
    assert product_reuse['result']['retained_rdevs']==sorted([product_reuse['readiness']['original_rdev'],product_reuse['readiness']['replacement_rdev']])
    assert product_reuse['readiness']['original_rdev']!=product_reuse['readiness']['replacement_rdev']
    assert product_reuse['result']['current_node_rdev']==product_reuse['readiness']['replacement_rdev']
    assert timeout['scenario']=='product-timeout' and timeout['inherited_retry_errno']==22
    assert timeout['same_owner_recovery'] is True and timeout['device_handles_retired'] is True
    assert len(timeout['waits_ms'])==4 and all(len(waits)==3 for waits in timeout['waits_ms'])
    assert all(70<=elapsed<800 for waits in timeout['waits_ms'] for elapsed in waits)
    assert timeout['close_ms']<800 and len(timeout['recoveries'])==3
    samples=[capture['sample'],retained['first_sample'],retained['second_sample'],retained['resumed_sample'],
             reuse['readiness']['first_sample'],reuse['result']['replacement_sample'],reuse['result']['original_sample'],
             ownership['initial'],ownership['preserved'],ownership['retry'],product['sample'],product_zero['sample'],
             product_reuse['readiness']['first_sample'],product_reuse['result']['replacement_sample'],product_reuse['result']['original_sample']]
    samples.extend(timeout['recoveries'])
    for sample in samples:
        assert sample['decoded_format']=='RGBA' and sample['frame_bytes']==sample['width']*sample['height']*4
        assert len(sample['frame_sha256'])==4 and len(set(sample['frame_sha256']))>=2
else:
    assert 'nokhwa' not in result
for name,path in zip(('boot.py','guest.py'),sys.argv[3:5]):
    data=Path(path).read_bytes()
    assert result['sources'][name]=={'bytes':len(data),'sha256':hashlib.sha256(data).hexdigest()}
for capture in result['captures']:
    assert capture['principal']=='4000:4000' and capture['node']=='/dev/video2'
    assert capture['driver']=='vivid' and capture['native_zero_errno']==2
    assert (capture['width'],capture['height'],capture['format'],capture['frame_bytes'])==(320,180,'RGB3',172800)
    assert len(capture['frame_sha256'])==len(capture['pixel_color_counts'])==4
    assert len(set(capture['frame_sha256']))>=2 and min(capture['pixel_color_counts'])>=8
print('MEDIA_KERNEL_OBSERVATION='+json.dumps({'prepared':prepared,'fixture':result},sort_keys=True))
PY
    if [ "$MEDIA_NOKHWA" -eq 1 ]; then
        require_exact_fixed_receipt "MEDIA_NOKHWA_FIXTURE=pass source=$FOCUSED_TEST_COMMIT capture=decoded two-retained=independent node-reuse=fresh-handle stream=exclusive-retry supplier=executed product=unexecuted cleanup=joined" 'native camera device ownership'
        require_exact_fixed_receipt "MEDIA_CAMERA_MODULE=pass source=$FOCUSED_TEST_COMMIT nonzero=decoded catalog=retained replacement=independent overlap=shared application=unexecuted" 'production retained camera catalog'
    fi
elif [ "$MODE" = host-network-tests ]; then
    require_exact_fixed_receipt \
        'VM_HOST_NETWORK_TESTS=pass controls=4 restrictions=native inheritance=fork-exec unix=roundtrip netlink=socket-diag ip=denied x32=SIGSYS descriptors=closed-or-refused' \
        'actual native host network restriction'
    require_exact_fixed_receipt 'VM_HOST_NETWORK_VM=pass uid=4000 caps=none source=readonly network=none cleanup=joined' \
        'host network test guest cleanup'
    /usr/bin/grep -Eo 'VM_HOST_NETWORK_NATIVE=\{.*\}' "$SERIAL_LOG"
elif [ "$MODE" = dependency-inventory ]; then
    require_exact_fixed_receipt \
        "DEPENDENCY_INVENTORY_VM=pass uid=1000 gid=1000 caps=none nnp=yes index_sha256=$inventory_index_sha helper_sha256=$inventory_helper_sha source=readonly network=none cleanup=joined" \
        'actual dependency inventory and index binding'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'dependency inventory guest completion'
elif [ "$MODE" = ledger-token-count ]; then
    require_exact_fixed_receipt 'VM_ARTIFACT_CACHE=pass capacity=16 cases=21 filesystem=native writes=none' \
        'retained artifact generation admission and read-only refusal'
    require_exact_fixed_receipt 'VM_TRANSIENT_PROFILE_LIMITS=pass ledger_guest_mib=2048 scratch_gib=4 overlay_gib=1 headroom_gib=6 overhead_gib=1 storage_headroom_gib=64 share_gib=3 diagnostics_gib=1' \
        'VM storage profile limits and guest binding'
    require_exact_fixed_receipt 'VM_TRANSIENT_RAM_ADMISSION=pass cases=3 scratch=excluded insufficient_ram=refused' \
        'RAM admission arithmetic and refusal'
    require_exact_fixed_receipt 'VM_TRANSIENT_STORAGE_ADMISSION=pass free_space=native insufficient_storage=refused' \
        'native disk admission refusal and its status'
    require_exact_fixed_receipt 'VM_TRANSIENT_ABSENT_STORAGE=pass operations=7 mount=absent created=none' \
        'refusal of absent VM storage without a fallback'
    require_exact_fixed_receipt 'VM_TRANSIENT_WORKLOAD_ADMISSION=pass allocation=not-entered' \
        'VM workload class selection and unconfigured workload refusal'
    require_exact_fixed_receipt 'VM_TRANSIENT_ROOT_REFUSAL=pass operations=11 principal=root qemu=not-started' \
        'VM storage root refusal'
    require_exact_fixed_receipt 'VM_TRANSIENT_WAIT_REFUSAL=pass principal=4000 sigchld=ignored qemu=not-started' \
        'VM storage child-wait refusal'
    require_exact_fixed_receipt 'VM_TRANSIENT_WATCH=pass cases=11 disappeared=3 refusals=7 older_yields=1 stuck_queue=1 filesystem=native schedule=controlled memory=fixed qemu=not-started children=joined' \
        'VM storage monitor filesystem lifetime and refusal cases'
    require_exact_fixed_receipt 'VM_TRANSIENT_ACCOUNTING=pass guest_memory=native-memfd counted=once stranger=ignored' \
        'VM memory reservation against real guest memory'
    require_exact_fixed_receipt 'VM_TRANSIENT_SHORTAGE=pass runs=4 dip=tolerated stopped=fewest-youngest-first hung=next' \
        'VM monitors that decide together during a shortage'
    require_exact_fixed_receipt 'VM_TRANSIENT_QUEUE=pass overlap=4 fifth=waits memory=reserved order=arrival pass=bounded unfit=not-blocking dip=tolerated stopped=not-blocking old=limit-2 alone=writer,timing,batched outside=exclusive expired=75 caller_held=2' \
        'VM run queue order, overlap and exclusion'
    require_exact_fixed_receipt 'VM_TRANSIENT_QUEUE_KILLS=pass waiting=left admitting=unlocked running=reserved-until-last-process' \
        'VM run queue after killed processes'
    require_exact_fixed_receipt 'VM_TRANSIENT_RECOVERY=pass reserve=named retained=refused live=kept foreign=refused outside=refused stuck_queue=75 reconciled=removed readmission=pass' \
        'interrupted VM workspace refusal and reconciliation'
    require_exact_fixed_receipt 'VM_TRANSIENT_SUPERVISOR=pass cases=3 normal=joined graceful=joined stubborn=killed-joined signals=pidfd qmp=fixture qemu=not-started' \
        'VM storage supervisor native child cancellation and joins'
    require_exact_fixed_receipt 'VM_TRANSIENT_LIFETIME=pass supervisor=killed monitor=killed launcher=killed orphans=none' \
        'VM process lifetimes after one killed process'
    require_exact_fixed_receipt 'VM_TRANSIENT_STARTUP=pass cases=2 greeting=killed-joined response=killed-joined admission=not-reached qmp=fixture qemu=not-started' \
        'VM storage supervisor startup cancellation and joins'
    require_exact_fixed_receipt 'VM_TRANSIENT_EARLY_STARTUP=pass cases=2 launch-cancel=joined install-failure=no-child handlers=restored qmp=fixture qemu=not-started' \
        'VM storage supervisor creation cancellation and partial handler installation'
    ledger_vm_receipt="LEDGER_TOKEN_COUNT_VM=pass uid=4000 gid=4000 caps=none nnp=yes input_sha256=$ledger_input_sha recipe_sha256=$ledger_recipe_sha source=readonly network=none docker=retired scratch=retired cleanup=joined"
    require_exact_fixed_receipt "$ledger_vm_receipt" 'actual ledger token count execution and finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'ledger token-count guest completion'
    /usr/bin/python3 -B -I -S - "$SERIAL_LOG" "$ledger_input_sha" "$ledger_recipe_sha" \
        "$SHA256_LEDGER_TOKENIZER_ARCHIVE" "$SHA256_LEDGER_TOKENIZER_WHEEL" \
        "$SHA256_LEDGER_TOKENIZER_RANKS" "$(/usr/bin/stat -c '%s' "$HARDENING_SOURCE")" \
        "$requirements_input_sha" "$requirements_input_bytes" <<'PY'
import json
import re
import sys
from pathlib import Path
raw = Path(sys.argv[1]).read_bytes()
expected = dict(zip(("input_sha256", "recipe_sha256", "archive_sha256",
                     "wheel_sha256", "ranks_sha256"), sys.argv[2:7]))
expected.update(method="tiktoken-0.12.0/cl100k_base/encode_ordinary",
                text_handling="whole-file-strict-UTF8-no-normalization-literal-specials",
                round_trip=True, known_controls=7)
documents = [("LEDGER_TOKEN_COUNT", sys.argv[2], int(sys.argv[7]))]
if sys.argv[8]:
    documents.append(("REQUIREMENTS_TOKEN_COUNT", sys.argv[8], int(sys.argv[9])))
elif b'REQUIREMENTS_TOKEN_COUNT=' in raw:
    raise SystemExit("Unrequested requirements token count")
for label, input_sha, input_bytes in documents:
    key = label.encode() + b'='
    records = re.findall(re.escape(key) + rb'(\{[^\r\n]*\})\r?(?:\n|$)', raw)
    if len(records) != 1 or raw.count(key) != 1:
        raise SystemExit("Actual document count is missing or duplicated: " + label)
    result = json.loads(records[0])
    context = dict(expected, input_sha256=input_sha, input_bytes=input_bytes)
    if any(result.get(key) != value for key, value in context.items()):
        raise SystemExit("Actual document count context differs: " + label)
    if type(result.get("tokens")) is not int or not 0 < result["tokens"] <= input_bytes:
        raise SystemExit("Actual document token count is invalid: " + label)
    if not re.fullmatch(r"3\.11\.[0-9]+", result.get("python", "")):
        raise SystemExit("Tokenizer Python runtime differs")
    if not re.fullmatch(r"[0-9a-f]{64}", result.get("native_sha256", "")):
        raise SystemExit("Executed tokenizer identity is absent")
    print(label + "=" + json.dumps(result, sort_keys=True, separators=(",", ":")))
PY
    printf '%s\n' "$ledger_vm_receipt"
elif [ "$MODE" = pe-canonicalizer-tests ]; then
    require_exact_fixed_receipt 'PE_CANONICALIZER_CONTROLS=pass bytes=exact malformed=refused publication=noclobber' \
        'PE canonicalizer existing controls'
    require_exact_fixed_receipt 'PE_EMPTY_REPRO=pass cases=3 bytes=exact idempotent=yes filesystem=actual' \
        'PE canonicalizer empty REPRO cases'
    require_exact_fixed_receipt \
        "PE_CANONICALIZER_VM=pass uid=4000 gid=4000 source_sha256=$(/usr/bin/sha256sum "$PE_CANONICALIZER_SOURCE" | /usr/bin/awk '{print $1}') source=readonly network=none windows=unexecuted docker=retired scratch=retired cleanup=joined" \
        'PE canonicalizer source and cleanup'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'PE canonicalizer completion'
    /usr/bin/grep -E '^PE_CANONICALIZER_CONTROLS=|^PE_EMPTY_REPRO=' "$SERIAL_LOG"
elif [ "$MODE" = windows-service-result-tests ]; then
    require_exact_fixed_receipt 'WINDOWS_SERVICE_HASH=pass tests=7 bytes=67108864 address_space=50331648 filesystem=actual children=joined windows=unexecuted' \
        'Windows service-result bounded artifact hashing'
    require_exact_fixed_receipt \
        "WINDOWS_SERVICE_RESULT_VM=pass uid=4000 gid=4000 checker_sha256=$(/usr/bin/sha256sum "$WINDOWS_SERVICE_RESULT_SOURCE" | /usr/bin/awk '{print $1}') tests_sha256=$(/usr/bin/sha256sum "$WINDOWS_SERVICE_HASH_TEST" | /usr/bin/awk '{print $1}') source=readonly network=none docker=retired scratch=retired cleanup=joined" \
        'Windows service-result guest cleanup and source binding'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Windows service-result completion'
    /usr/bin/grep -F 'WINDOWS_SERVICE_HASH=pass' "$SERIAL_LOG"
elif [ "$MODE" = fixed-archive-tests ]; then
    fixed_archive_vm_receipt="FIXED_ARCHIVE_TESTS_VM=pass uid=4000 gid=4000 helper_sha256=$(/usr/bin/sha256sum "$FIXED_ARCHIVE_HELPER" | /usr/bin/awk '{print $1}') wix_retire_sha256=$(/usr/bin/sha256sum "$FIXED_ARCHIVE_WIX_RETIRE" | /usr/bin/awk '{print $1}') source=readonly responses=injected filesystem=actual network=none docker=retired scratch=retired cleanup=joined"
    require_exact_fixed_receipt 'fixed archive transaction self-test: PASS' 'adversarial archive transaction result'
    require_exact_fixed_receipt 'online-wix-nuget-retire: self-test PASS' 'WiX archive retirement result'
    require_exact_fixed_receipt 'VERIFIER_VM_BASE_METADATA=pass cases=22 profiles=400,444 source=production metadata=actual cleanup=joined' 'base metadata admission result'
    require_exact_fixed_receipt "$fixed_archive_vm_receipt" 'fixed-archive source and finality result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'fixed-archive guest completion'
    printf '%s\n' 'VERIFIER_VM_BASE_METADATA=pass cases=22 profiles=400,444 source=production metadata=actual cleanup=joined' \
        'fixed archive transaction self-test: PASS' "$fixed_archive_vm_receipt"
elif [ "$MODE" = linux-flutter-artifact-tests ]; then
    linux_flutter_test_receipt='LINUX_FLUTTER_ARTIFACT=pass fixture=system-elf-and-assets cases=24 publication=noclobber admission=exact execution=guest-only cleanup=joined'
    require_exact_fixed_receipt \
        'VERIFIER_VM_RUN_ADMISSION=pass retained=refused file=refused symlink=refused lock=refused unsafe=refused concurrent=16 winners=1 overlap=2 writer=alone cross_root_marker=refused active_lock=retained engine_capsule=refused cleanup=joined' \
        'Linux app build/run admission result'
    linux_flutter_vm_receipt="LINUX_FLUTTER_ARTIFACT_TESTS_VM=pass cases=24 uid=4000 gid=4000 root=refused foreign=refused materializer=refused-before-files test_sha256=$(/usr/bin/sha256sum "$LINUX_FLUTTER_ARTIFACT_TEST" | /usr/bin/awk '{ print $1 }') helper_sha256=$(/usr/bin/sha256sum "$LINUX_FLUTTER_ARTIFACT_SOURCE" | /usr/bin/awk '{ print $1 }') source=readonly docker=retired network=none cleanup=joined"
    require_exact_fixed_receipt "$linux_flutter_test_receipt" 'native Linux app-capsule result'
    require_exact_fixed_receipt \
        'ELF_SHARED_ROLE_NATIVE=pass program=exec library=dlopen program-as-library=loader-refused admission=refused-before-materialization' \
        'native ELF library loading and wrong-role refusal'
    require_exact_fixed_receipt "$linux_flutter_vm_receipt" 'Linux app-capsule source/finality result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Linux app-capsule cloud-init completion'
    printf '%s\n' "$linux_flutter_test_receipt" "$linux_flutter_vm_receipt"
elif [ "$MODE" = x11-display-tests ] && [ "$X11_CLIPBOARD_ONLY" -eq 1 ]; then
    require_exact_fixed_receipt \
        'CLIPBOARD_LISTENER_NATIVE=pass scope=linux-component source=production master=owned-x11 callbacks=actual old=retained current=joined late_admission=refused startup_observer=retired tests=15 network=none cleanup=joined' \
        'native clipboard component old/current worker retirement, terminal admission and startup observer regression'
    require_exact_fixed_receipt \
        'CLIPBOARD_LISTENER_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined' \
        'clipboard listener guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'clipboard listener completion'
elif [ "$MODE" = x11-display-tests ] && [ "$X11_KEY_INPUT_ONLY" -eq 1 ]; then
    require_exact_fixed_receipt \
        'X11_ENIGO_PENDING_INPUT=pass source=complete-linux-enigo-and-provider faults=restore-submission,key-release cases=16 unwind=8 ordinary_refusals=176 text_refusals=128 owned_button_releases=16 ordinary_output=none pending_keys=preserved mapping=retained teardown=text-before-display mapping_final=restored keys_final=clear descriptors=retired tasks=retired whole_app=false' \
        'pending text cleanup refuses ordinary pointer and keyboard-state admission while permitting owned button retirement'
    require_exact_fixed_receipt \
        'X11_ENIGO_RETIREMENT_NATIVE=pass retry_cases=16 abort_cases=4 unwind_cases=10 refused_free_calls=24 failed_owners=retained retry_owners=retired servers=joined sockets=absent scope=backend-provider-retirement whole_app=false' \
        'native retirement retains failed owners and proves retry or process termination before parent Display teardown'
    require_exact_fixed_receipt \
        'XDO_TEXT_SUBMISSION_NATIVE=pass cases=144 mapped=136 scratch=8 mapped_repeats=2 scratch_repeats=4 delays=0,12000 held_profiles=4 submission_refusals=168 pending=84 later_refused=252 recovery=144 events=920 acquisition=checked retirement=reverse accepted_keys=retained scratch_retirement=after-keys logical_keys=each-leg symbols=live-map held=preserved mapping=restored descriptors=retired tasks=retired sanitizer=address provider=current-only whole_app=false' \
        'text submission refusals retain accepted presses through reverse retirement before scratch restoration'
    require_exact_fixed_receipt \
        'XDO_TEXT_MODIFIER_ROLES_NATIVE=pass repeats=4 delays=0,12000 held_profiles=4 pairs=32 events=96 main_legs=64 modifier_slots=2 physical_modifier=single role_collision_refused=16 refusal_effects=none recovery=same-context order=dependency-reversed symbols=both-legs logical_keys=each-leg held=preserved mapping=restored descriptors=retired tasks=retired sanitizer=address provider=current-only whole_app=false' \
        'shared text modifier codes are owned once and main/modifier collisions refuse before effects'
    require_exact_fixed_receipt \
        'XDO_TEXT_MODIFIER_ORDER_NATIVE=pass repeats=4 delays=0,12000 held_profiles=4 pairs=32 events=128 main_legs=64 order=dependency-reversed symbols=both-legs logical_keys=each-leg held=preserved mapping=restored descriptors=retired tasks=retired sanitizer=address provider=current-only whole_app=false' \
        'temporary text modifiers remain live through main release and retire in reverse order'
    require_exact_fixed_receipt \
        'X11_ENIGO_CLEANUP_REFUSAL=pass source=complete-backend-and-provider faults=restore-submission,key-release repeats=4 cases=16 unwind=8 later_requests=128 native_calls=16 contexts=32 events=32 pending=retained teardown=text-before-display mapping=restored keys=clear descriptors=retired tasks=retired whole_app=false' \
        'pending native keys and scratch context retire before their borrowed Display during drop and unwind'
    require_exact_fixed_receipt \
        'XDO_TEXT_KEYMAP_NATIVE=pass faults=7 repeats=4 scalars=3 refused=84 recovery=84 events=168 snapshot=single refusal_effects=none replies=retired errors=retired mapping=restored keys=clear descriptors=retired tasks=retired sanitizer=address whole_app=false' \
        'checked per-scalar keymap admission refuses before text effects and retires returned replies'
    require_exact_fixed_receipt \
        'XDO_TEXT_HELD_NATIVE=pass repeats=4 modifier_profiles=4 modifier_pairs=16 mapped_refused=8 scratch_refused=4 scratch_recovery=4 events=48 held=preserved snapshot=single refusal_effects=none mapping=restored keys=clear descriptors=retired tasks=retired sanitizer=address whole_app=false' \
        'text preserves held modifiers and refuses held mapped or sole scratch keys'
    require_exact_fixed_receipt \
        'XDO_CURSOR_POSITION_NATIVE=pass selectors=3 contexts=12 moves=96 roots=0,1 starting_root=opposite selected_root=observed retained_display=unchanged callbacks=paired descriptors=retired tasks=retired scope=production-platform-component whole_app=false' \
        'actual platform cursor movement reaches the retained Display screen'
    require_exact_fixed_receipt \
        'XDO_TEXT_GROUP_NATIVE=pass groups=0,1,2,3 policies=wrap,clamp,redirect,redirect-outside repeats=4 cases=136 events=272 mapped=68 scratch=68 group_locks=0 symbols=observed-in-request locked_group=preserved latch=consumed mapping=restored keys=clear descriptors=retired tasks=retired sanitizer=address whole_app=false' \
        'text scalars resolve the current per-key group without global group writes'
    require_exact_fixed_receipt \
        'XDO_KEY_MODIFIER_NATIVE=pass cases=24 repeats=4 faults=6 refused=24 recovery=24 events=96 modifier_queries=48 modifier_frees=44 pair_snapshot=single refusal_effects=none maps=unchanged keys=clear descriptors=retired tasks=retired sanitizer=address whole_app=false' \
        'complete native modifier admission, same-context recovery and paired snapshot retirement'
    require_exact_fixed_receipt \
        'XDO_KEY_STATE_NATIVE=pass cases=36 repeats=4 faults=3 scalars=3 refused=36 recovery=36 events=72 state_queries=72 pair_snapshot=single refusal_effects=none maps=unchanged keys=clear descriptors=retired tasks=retired sanitizer=address whole_app=false' \
        'checked native keyboard-state admission and recovery on each retained context'
    require_exact_fixed_receipt \
        'XDO_TEXT_SCALAR_NATIVE=pass cases=332 repeats=4 refused=284 accepted=48 events=96 controls=all-C0,C1 boundaries=Latin1,Unicode invalid=pre-input-refused key_storage=stack product_allocations=0 pair_queries=40 pair_frees=40 maps=unchanged keys=clear descriptors=retired tasks=retired sanitizer=address whole_heap=false whole_app=false' \
        'text scalar admission rejects invalid controls and scalars before input and retains a matched pair'
    require_exact_fixed_receipt \
        'XDO_SCRATCH_NATIVE=pass cases=20 repeats=4 highest=delivered mapped_query=absent missing_map=refused invalid_width=refused full_map=refused events=16 maps=unchanged queries=16 frees=12 descriptors=retired tasks=retired sanitizer=address leak_scope=unclaimed whole_app=false' \
        'text-pair native scratch bounds, refusal and returned map ownership'
    require_exact_fixed_receipt \
        'XDO_SCRATCH_DISPLAY=retired owner=dedicated-xvfb server=joined socket=absent lock=absent later_tests=fresh-display' \
        'owned scratch display retirement before a fresh native server'
    require_exact_fixed_receipt \
        'XDO_CONSTRUCTOR_NATIVE=pass cases=276 faults=22 paths=3 repeats=4 accepted=12 refused=264 events=24 xtest_refusal=pre-allocation snapshot=single allocations=paired maps=paired display_transfer=success-only caller_display=usable descriptors=retired tasks=retired sanitizer=address heap_scope=owned-allocations whole_app=false' \
        'constructor ownership through the current public keyboard API'
    require_exact_fixed_receipt \
        'XDO_INPUT_API_NATIVE=pass providers=1 exports=11 scope=closed-private-abi' \
        'production-helper provider exposes exactly the private input ABI'
    [ "$(/usr/bin/grep -Fc 'XDO_LOADER_COMPONENT=pass scenario=complete pointer=absolute,relative button=pressed,released shift=pressed,released key=a,a input=xtest retired_lookups=63 retired_symbols=absent descriptors=retired' "$SERIAL_LOG")" -eq 2 ] \
        || fail 'native symbol refusal is absent from complete or staged provider execution'
    require_exact_fixed_receipt \
        'X11_ENIGO_NATIVE=pass source=complete-backend api=production-declarations selectors_refused=18 canonical_screens=3 contexts=24 context_refusals=32 constructor_unwinds=16 display_connections=one pointer=selected-root callbacks=paired descriptors=retired threads=retired scope=xdo-backend' \
        'current Enigo backend ownership and selected display'
    require_exact_fixed_receipt \
        'XDO_MOUSE_MODIFIERS_NATIVE=pass held=0,1,9,10,12 repeats=4 cases=20 events=40 input=xtest physical_button=pressed,released window=owned state=preserved keys=unchanged mapping=restored descriptors=retired tasks=retired scope=private-native-component' \
        'XTEST mouse events and physical button state preserve held modifiers'
    require_exact_fixed_receipt \
        'X11_ENIGO_TEXT_NATIVE=pass source=complete-backend locale_scenarios=3 scalar_pairs=21 events=42 controls=preadmission-refused keys=clear observers=joined descriptors=retired scope=native-key-events whole_app=false' \
        'current numeric Unicode and control-key events across three locale conditions'
    require_exact_fixed_receipt \
        'X11_ENIGO_LAYOUT_NATIVE=pass source=complete-backend map=changed-after-construction cases=2 scalar_pairs=33 events=66 mapping_refusals=2 keys=clear children=joined descriptors=retired keymap_descriptors=freed scope=native-key-events whole_app=false' \
        'fresh text mapping and native retirement on the corrected provider'
    require_exact_fixed_receipt \
        'X11_ENIGO_ROUTE_NATIVE=pass source=production-backend current_accepts=0 scenarios=constructor,diagnostic-display-change listener=container-loopback-only peer=closed children=joined scope=xdo-backend' \
        'current input and diagnostic constructors remain on their retained Unix route'
    require_exact_fixed_receipt \
        'X11_XDO_PACKAGE_ELF=pass variants=1 required=true runpath=absent full_package=unexecuted' \
        'current private provider ELF policy'
    require_exact_fixed_receipt \
        'XDO_LOADER_BUILD_PHASE=pass source=readonly compile_uid=4000 providers=5' \
        'complete production loader and Enigo compiled with authenticated dependencies'
    require_exact_fixed_receipt \
        'XDO_ENIGO_RETIRED_API=refused emission_methods=4 custom_backend_methods=4 boolean_state_methods=1 crate=complete-linux-source compiler=rustc-1.75.0 artifact=absent runtime=unexecuted' \
        'retired Enigo emission and custom-backend methods are absent from the compiled crate'
    require_exact_fixed_receipt \
        'XDO_INPUT_STATE_NATIVE=pass faults=23 repeats=4 refused=92 recovery=92 output=unpublished-on-error effects=none replies=retired pointer_screens=2 button_mask=preserved mapping=unchanged descriptors=retired tasks=retired sanitizer=address whole_app=false' \
        'checked native state queries retire replies and refuse without publishing state or input effects'
    [ "$(/usr/bin/grep -Fc 'XDO_ENIGO_STATE=pass contexts=8 modifiers=8 locks=2 exact_sides=distinct family=union state=server-observed source=complete-linux-crate' "$SERIAL_LOG")" -eq 2 ] \
        || fail 'exact modifier and lock states are absent from complete or staged Enigo execution'
    [ "$(/usr/bin/grep -Fc 'XDO_ENIGO_SHORTCUTS=pass contexts=8 chords=4 control_sides=both shift=both native_text=ctrl_a native_pairs=32 held_keys=preserved released=confirmed' "$SERIAL_LOG")" -eq 2 ] \
        || fail 'native character shortcuts are absent from complete or staged Enigo execution'
    for key_scenario in no-xtest missing-key-input missing-mouse-up wrong-version writable absent reject-text; do
        require_exact_fixed_receipt \
            "XDO_LOADER_NATIVE=pass scenario=$key_scenario source=production network=none uid=4000 cleanup=joined" \
            'current production loader and Enigo refusal boundary'
    done
    require_exact_fixed_receipt \
        'XDO_LOADER_COMPONENT=pass scenario=no-xtest constructors=refused extension=absent paths=3 borrowed_display=usable descriptors=retired' \
        'real XTEST absence refuses all constructors and preserves caller display ownership'
    require_exact_fixed_receipt \
        'XDO_KEY_INPUT_SHARD=pass source=production-components provider=current-only parser=absent real_events=observed maps=restored network=none uid=4000 cleanup=joined whole_app=false' \
        'focused current-provider key-input finality'
    require_exact_fixed_receipt \
        'XDO_KEY_INPUT_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined' \
        'key-input guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'key-input guest completion'
elif [ "$MODE" = x11-display-tests ] && [ "$X11_FOCUS_ONLY" -eq 1 ]; then
    require_exact_fixed_receipt \
        'X11_FOCUS_ROUTE_NATIVE=pass old=tcp-fallback current=unix-only old_accepts=1 current_accepts=0 listener=container-loopback-only peer=closed children=joined scope=focus-component' \
        'focus native local-route exclusion'
    require_exact_fixed_receipt \
        'X11_FOCUS_LIFECYCLE_NATIVE=pass old=fragmented-and-send-wait source=complete-module deadline_ms=100 stalled=4 dead=4 fragmented=4 backpressure=4 constructor=4 recovery=same-owner-fresh-connection allocations=paired descriptors=retired deadline_workers=joined relay=owned-and-joined server=owned-and-joined network=none scope=focus-component' \
        'focus native setup and established cancellation, retirement and recovery'
    require_exact_fixed_receipt \
        'X11_FOCUS_AUTH_NATIVE=pass protocols=MIT-MAGIC-COOKIE-1,XDM-AUTHORIZATION-1 cases=8 valid=4 wrong=2 missing=2 geometry=server-real descriptors=retired workers=joined server=owned-and-joined scope=focus-component' \
        'focus native authentication protocols'
    require_exact_fixed_receipt \
        'X11_FOCUS_AUTH_FILE_BASELINE=pass old=fifo-wait reader=actual hold_ms=300 release=owned-writer-eof child=joined scope=focus-component' \
        'old focus authentication actual FIFO wait'
    require_exact_fixed_receipt \
        'X11_FOCUS_AUTH_FILE_NATIVE=pass protocols=2 refusals=20 recovery=same-owner selection_cases=20 max_bytes=1048576 geometry=server-real descriptors=retired workers=joined scope=focus-component' \
        'focus authentication-file refusal, same-owner recovery and exact selection'
    require_exact_fixed_receipt \
        'X11_FOCUS_NATIVE=pass source=production-module old=unrelated-error-swallowed cases=12 repeats=16 geometry=server-real destroy_after_geometry=16 unrelated_errors=16 setup_faults=7 selectors_refused=18 canonical=normalized screen=selected constructors_refused=16 thread_exits=16 allocations=paired descriptors=retired deadline_workers=constant-and-joined handler=unchanged scope=focus-component' \
        'focus native request ownership and complete query module'
    require_exact_fixed_receipt \
        'X11_FOCUS_SHARD=pass source=complete-focus-modules query=real deadline=owned authentication=bounded network=none uid=4000 cleanup=joined whole_app=false' \
        'complete focus shard outcome'
    require_exact_fixed_receipt \
        'X11_FOCUS_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined' \
        'focus guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'focus guest completion'
elif [ "$MODE" = x11-display-tests ] && [ "$X11_CURSOR_IMAGE_ONLY" -eq 1 ]; then
    require_exact_fixed_receipt \
        'LINUX_CURSOR_IMAGE_NATIVE=pass registrations=128 shapes=128 images=finalized gtk=real xfixes=real codec=double scope=component network=none cleanup=joined' \
        'native cursor image ownership and presentation'
    require_exact_fixed_receipt \
        'LINUX_CURSOR_IMAGE_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined' \
        'native cursor guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'cursor guest completion'
elif [ "$MODE" = x11-display-tests ] && [ "$X11_MONITOR_TOPOLOGY_ONLY" -eq 1 ]; then
    require_exact_fixed_receipt \
        'X11_MONITOR_TOPOLOGY_READY=pass monitors=2 root=1280x480 geometry=640x480+0+0,640x480+640+0 pixels=red,blue pointer=left-right-left' \
        'two-monitor geometry and independent pixel/pointer calibration'
    require_exact_fixed_receipt \
        'X11_MONITOR_CAPTURE=pass monitors=2 origin=exact dimensions=640x480 pixels=red,blue samples=first-center-last source=production-public-capture' \
        'production capture of distinct monitors on one root'
    require_exact_fixed_receipt \
        'X11_MONITOR_TOPOLOGY_RETIRED=pass monitors=automatic-single' \
        'exact monitor retirement'
    require_exact_fixed_receipt \
        'X11_MONITOR_TOPOLOGY_SHARD=pass source=production-public-capture monitors=2 pointer=fixture-calibrated server=owned-and-joined network=none uid=4000 cleanup=joined whole_app=false' \
        'monitor topology result and joined cleanup'
    require_exact_fixed_receipt \
        'X11_MONITOR_TOPOLOGY_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined' \
        'monitor topology guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'monitor topology completion'
elif [ "$MODE" = x11-display-tests ] && [ "$X11_CONTEXTS_ONLY" -eq 1 ]; then
    require_exact_fixed_receipt \
        'X11_CONTEXT_SEQUENCE=pass phases=4 workers=8 queries=4096 preludes=2 focus=independent-reference input_focus=preserved nondefault_focus=accepted final_focus=restored children=joined' \
        'native context concurrency across input-state and nondefault-focus phases'
    require_exact_fixed_receipt \
        'X11_CONTEXTS_SHARD=pass source=production-context-and-input-query server=owned-and-joined network=none uid=4000 cleanup=joined whole_app=false' \
        'focused native context result and owned server cleanup'
    require_exact_fixed_receipt \
        'X11_CONTEXTS_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined' \
        'native context guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'native context completion'
elif [ "$MODE" = x11-display-tests ] && [ "$X11_CAPTURE_AUTH_ONLY" -eq 1 ]; then
    require_exact_fixed_receipt \
        'X11_CAPTURE_AUTH_NATIVE=pass phases=4 callers=direct,primary,all admitted=6 refused=6 frames=12 recovery=same-process pixels=red,blue descriptors=retired threads=retired segments=retired' \
        'native Xauthority admission, refusal and same-process capture recovery'
    require_exact_fixed_receipt \
        'X11_CAPTURE_AUTH_SHARD=pass source=production-capture-and-public-wrapper authentication=native-cookie server=owned-and-joined network=none uid=4000 cleanup=joined whole_app=false' \
        'authenticated capture and exact server retirement'
    require_exact_fixed_receipt \
        'X11_CAPTURE_AUTH_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined' \
        'capture authentication guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'capture authentication completion'
elif [ "$MODE" = x11-display-tests ] && [ "$X11_CAPTURE_MAPPING_ONLY" -eq 1 ]; then
    require_exact_fixed_receipt \
        'X11_SHM_MAPPING_NATIVE=pass callers=direct,public repeats=8 readonly_cases=16 writable_calibrations=2 offsets=first,last readonly_copy=EFAULT control_copy=accepted alias=same-segment pixels=red,blue mapping=retained descriptors=retired segments=retired' \
        'production capture mapping rejects native kernel writes with writable same-segment calibration'
    require_exact_fixed_receipt \
        'X11_CAPTURE_MAPPING_SHARD=pass source=production-capture-and-public-wrapper kernel=actual server=owned-and-joined network=none uid=4000 cleanup=joined whole_app=false' \
        'focused capture mapping result and exact native cleanup'
    require_exact_fixed_receipt \
        'X11_CAPTURE_MAPPING_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined' \
        'capture mapping guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'capture mapping completion'
elif [ "$MODE" = x11-display-tests ]; then
    require_exact_fixed_receipt \
        'X11_ENIGO_RETIREMENT_NATIVE=pass retry_cases=16 abort_cases=4 unwind_cases=10 refused_free_calls=24 failed_owners=retained retry_owners=retired servers=joined sockets=absent scope=backend-provider-retirement whole_app=false' \
        'native retirement retains failed owners and proves retry or process termination before parent Display teardown'
    require_exact_fixed_receipt \
        'XDO_TEXT_SUBMISSION_NATIVE=pass cases=144 mapped=136 scratch=8 mapped_repeats=2 scratch_repeats=4 delays=0,12000 held_profiles=4 submission_refusals=168 pending=84 later_refused=252 recovery=144 events=920 acquisition=checked retirement=reverse accepted_keys=retained scratch_retirement=after-keys logical_keys=each-leg symbols=live-map held=preserved mapping=restored descriptors=retired tasks=retired sanitizer=address provider=current-only whole_app=false' \
        'text submission refusals retain accepted presses through reverse retirement before scratch restoration'
    require_exact_fixed_receipt \
        'XDO_TEXT_MODIFIER_ROLES_NATIVE=pass repeats=4 delays=0,12000 held_profiles=4 pairs=32 events=96 main_legs=64 modifier_slots=2 physical_modifier=single role_collision_refused=16 refusal_effects=none recovery=same-context order=dependency-reversed symbols=both-legs logical_keys=each-leg held=preserved mapping=restored descriptors=retired tasks=retired sanitizer=address provider=current-only whole_app=false' \
        'shared text modifier codes are owned once and main/modifier collisions refuse before effects'
    require_exact_fixed_receipt \
        'XDO_TEXT_MODIFIER_ORDER_NATIVE=pass repeats=4 delays=0,12000 held_profiles=4 pairs=32 events=128 main_legs=64 order=dependency-reversed symbols=both-legs logical_keys=each-leg held=preserved mapping=restored descriptors=retired tasks=retired sanitizer=address provider=current-only whole_app=false' \
        'temporary text modifiers remain live through main release and retire in reverse order'
    require_exact_fixed_receipt \
        'X11_ENIGO_CLEANUP_REFUSAL=pass source=complete-backend-and-provider faults=restore-submission,key-release repeats=4 cases=16 unwind=8 later_requests=128 native_calls=16 contexts=32 events=32 pending=retained teardown=text-before-display mapping=restored keys=clear descriptors=retired tasks=retired whole_app=false' \
        'pending native keys and scratch context retire before their borrowed Display during drop and unwind'
    require_exact_fixed_receipt \
        'XDO_TEXT_KEYMAP_NATIVE=pass faults=7 repeats=4 scalars=3 refused=84 recovery=84 events=168 snapshot=single refusal_effects=none replies=retired errors=retired mapping=restored keys=clear descriptors=retired tasks=retired sanitizer=address whole_app=false' \
        'checked per-scalar keymap admission refuses before text effects and retires returned replies'
    require_exact_fixed_receipt \
        'XDO_TEXT_HELD_NATIVE=pass repeats=4 modifier_profiles=4 modifier_pairs=16 mapped_refused=8 scratch_refused=4 scratch_recovery=4 events=48 held=preserved snapshot=single refusal_effects=none mapping=restored keys=clear descriptors=retired tasks=retired sanitizer=address whole_app=false' \
        'text preserves held modifiers and refuses held mapped or sole scratch keys'
    require_exact_fixed_receipt \
        'XDO_TEXT_GROUP_NATIVE=pass groups=0,1,2,3 policies=wrap,clamp,redirect,redirect-outside repeats=4 cases=136 events=272 mapped=68 scratch=68 group_locks=0 symbols=observed-in-request locked_group=preserved latch=consumed mapping=restored keys=clear descriptors=retired tasks=retired sanitizer=address whole_app=false' \
        'text scalars resolve the current per-key group without global group writes'
    require_exact_fixed_receipt \
        'MACOS_CURSOR_SNAPSHOT_STATE=pass source=complete-module tests=5 zero_seed=accepted failed_capture=not-memoized stale_image=absent same_seed=reused publication_retry=captured-image unwind=empty reset=idempotent worker=joined scope=portable-cache-state macOS_native=false' \
        'portable production macOS cursor cache commits only complete images and retires exact state; not native macOS acceptance'
    require_exact_fixed_receipt \
        'X11_CURSOR_SNAPSHOT_NATIVE=pass source=complete-module old=two-query-call-shape serial_mismatches=32 current_snapshots=64 changes_between_phases=32 pixels=server-real second_query=absent query_calls=170 images=170 frees=170 live_image_peak=1 replacements=16 wrong_serial=refused repeated_consume=refused reset=discarded-and-idempotent retained_thread_exits=8 display_owners=9 descriptors=retired threads=joined scope=native-cursor-snapshot' \
        'one native cursor snapshot supplies paired serial and pixels across actual cursor changes, with bounded ownership and joined retirement'
    require_exact_fixed_receipt \
        'X11_CONCURRENT_CONTEXTS_NATIVE=pass source=complete-context-module native_init=ready-at-main fixture_init=none workers=8 simultaneous_contexts=16 unique_owners=16 reuses_per_owner=64 queries=1024 server=real callbacks=paired live_resources=observed descriptors=retired threads=joined scope=private-product-provider' \
        'production X11/XDO thread-owned contexts use the source-built private provider, run concurrently without fixture thread initialization and retire after join'
    require_exact_fixed_receipt \
        'X11_AUTH_NATIVE=pass source=complete-context-module components=xlib,xdo cases=4 valid=2 wrong=1 missing=1 contexts=4 refusals=4 queries=server-real callbacks=paired descriptors=retired threads=retired server=owned-and-joined credentials=private-fixture network=none scope=native-cookie-authentication' \
        'production X11/XDO constructors admit native cookie authentication and refuse wrong or missing credentials'
    require_exact_fixed_receipt \
        'X11_STARTUP_RETRY_NATIVE=pass source=complete-context-module old=exact-tls-initializers components=xlib,xdo cases=4 old=cached-failure current=same-worker-recovery cooldown_ms=1000 cooldown_calls=32 healthy_reuses=32 reentrant=refused queries=server-real callbacks=paired descriptors=retired threads=retired server=owned-and-joined scope=thread-context-startup' \
        'production thread-owned X11/XDO startup retry, cooldown, reuse and joined retirement'
    require_exact_fixed_receipt \
        'X11_ENIGO_NATIVE=pass source=complete-backend api=production-declarations selectors_refused=18 canonical_screens=3 contexts=24 context_refusals=32 constructor_unwinds=16 display_connections=one pointer=selected-root callbacks=paired descriptors=retired threads=retired scope=xdo-backend' \
        'complete production Enigo XDO backend selected-root pointer delivery and sole-display ownership across native refusal, constructor unwind and retirement'
    require_exact_fixed_receipt \
        'X11_ENIGO_ROUTE_NATIVE=pass source=production-backend current_accepts=0 scenarios=constructor,diagnostic-display-change listener=container-loopback-only peer=closed children=joined scope=xdo-backend' \
        'complete Enigo XDO backend retains one local-only display for input and diagnostic'
    require_exact_fixed_receipt \
        'X11_ENIGO_TEXT_NATIVE=pass source=complete-backend locale_scenarios=3 scalar_pairs=21 events=42 controls=preadmission-refused keys=clear observers=joined descriptors=retired scope=native-key-events whole_app=false' \
        'complete Enigo XDO backend delivers native Unicode key events without a locale dependency and releases every submitted key'
    require_exact_fixed_receipt \
        'X11_XDO_PACKAGE_ELF=pass variants=2 required=true runpath=absent full_package=unexecuted' \
        'actual built private XDO libraries satisfy the package ELF policy without an ambient runtime search path'
    require_exact_fixed_receipt \
        'XDO_CONSTRUCTOR_NATIVE=pass cases=276 faults=22 paths=3 repeats=4 accepted=12 refused=264 events=24 xtest_refusal=pre-allocation snapshot=single allocations=paired maps=paired display_transfer=success-only caller_display=usable descriptors=retired tasks=retired sanitizer=address heap_scope=owned-allocations whole_app=false' \
        'private native XDO constructors validate one map, retire partial allocations, transfer display ownership only on success and deliver real key events'
    require_exact_fixed_receipt \
        'XDO_SCRATCH_NATIVE=pass cases=20 repeats=4 highest=delivered mapped_query=absent missing_map=refused invalid_width=refused full_map=refused events=16 maps=unchanged queries=16 frees=12 descriptors=retired tasks=retired sanitizer=address leak_scope=unclaimed whole_app=false' \
        'native scratch-key inclusive bounds, exact map ownership, mapped-query bypass and pre-input refusal'
    require_exact_fixed_receipt \
        'XDO_SCRATCH_DISPLAY=retired owner=dedicated-xvfb server=joined socket=absent lock=absent later_tests=fresh-display' \
        'scratch-key fixture owns and joins its dedicated display before other native tests use a fresh server'
    require_exact_fixed_receipt \
        'XDO_MOUSE_MODIFIERS_NATIVE=pass held=0,1,9,10,12 repeats=4 cases=20 events=40 input=xtest physical_button=pressed,released window=owned state=preserved keys=unchanged mapping=restored descriptors=retired tasks=retired scope=private-native-component' \
        'private native mouse events preserve held modifiers without an unused key-list allocation'
    require_exact_fixed_receipt \
        'XDO_INPUT_API_NATIVE=pass providers=2 exports=11 scope=closed-private-abi' \
        'actual private providers expose exactly the eleven supported input APIs'
    require_exact_fixed_receipt \
        'X11_XDO_DESTRUCTOR_BEFORE=observed source_delta=one-call allocations=2 retirements=0 live=2 keys=correct children=joined scope=xdo-descriptor-class' \
        'same native source with the old destructor delivers keys but retains both enclosing descriptors'
    require_exact_fixed_receipt \
        'X11_ENIGO_LAYOUT_NATIVE=pass source=complete-backend map=changed-after-construction cases=2 scalar_pairs=33 events=66 mapping_refusals=2 keys=clear children=joined descriptors=retired keymap_descriptors=freed scope=native-key-events whole_app=false' \
        'complete Enigo XDO backend follows the actual keymap after a native layout change'
    require_exact_fixed_receipt \
        'X11_PLATFORM_ROUTE_NATIVE=pass source=production-constructors old=null-call-shape callers=xlib,xdo old_accepts=2 current_accepts=0 listener=container-loopback-only peer=closed children=joined scope=platform-constructors' \
        'production platform X11/XDO constructors cannot silently select localhost TCP'
    require_exact_fixed_receipt \
        'X11_CAPTURE_ROUTE_NATIVE=pass old=tcp-fallback current=unix-only old_accepts=1 current_accepts=0 listener=container-loopback-only peer=closed children=joined scope=capture-constructor' \
        'production local capture constructor cannot silently select localhost TCP'
    require_exact_fixed_receipt \
        'X11_CAPTURE_SELECTORS_NATIVE=pass selectors_refused=18 callers=direct,primary,all canonical=normalized screens=server-real descriptors=retired threads=retired scope=capture-constructor' \
        'production capture constructor selector refusal and native screen selection'
    require_exact_fixed_receipt \
        'X11_FOCUS_ROUTE_NATIVE=pass old=tcp-fallback current=unix-only old_accepts=1 current_accepts=0 listener=container-loopback-only peer=closed children=joined scope=focus-component' \
        'production local focus constructor cannot silently select localhost TCP'
    require_exact_fixed_receipt \
        'X11_FOCUS_LIFECYCLE_NATIVE=pass old=fragmented-and-send-wait source=complete-module deadline_ms=100 stalled=4 dead=4 fragmented=4 backpressure=4 constructor=4 recovery=same-owner-fresh-connection allocations=paired descriptors=retired deadline_workers=joined relay=owned-and-joined server=owned-and-joined network=none scope=focus-component' \
        'production focus setup and established I/O cancellation, retirement and same-owner server recovery'
    require_exact_fixed_receipt \
        'X11_FOCUS_AUTH_NATIVE=pass protocols=MIT-MAGIC-COOKIE-1,XDM-AUTHORIZATION-1 cases=8 valid=4 wrong=2 missing=2 geometry=server-real descriptors=retired workers=joined server=owned-and-joined scope=focus-component' \
        'production focus preserves valid native authentication and refuses wrong/missing credentials'
    require_exact_fixed_receipt \
        'X11_FOCUS_AUTH_FILE_BASELINE=pass old=fifo-wait reader=actual hold_ms=300 release=owned-writer-eof child=joined scope=focus-component' \
        'historical complete focus module waits for the actual authentication FIFO reader'
    require_exact_fixed_receipt \
        'X11_FOCUS_AUTH_FILE_NATIVE=pass protocols=2 refusals=20 recovery=same-owner selection_cases=20 max_bytes=1048576 geometry=server-real descriptors=retired workers=joined scope=focus-component' \
        'production focus rejects invalid authentication files and preserves protocol selection with same-owner recovery'
    require_exact_fixed_receipt \
        'X11_FOCUS_NATIVE=pass source=production-module old=unrelated-error-swallowed cases=12 repeats=16 geometry=server-real destroy_after_geometry=16 unrelated_errors=16 setup_faults=7 selectors_refused=18 canonical=normalized screen=selected constructors_refused=16 thread_exits=16 allocations=paired descriptors=retired deadline_workers=constant-and-joined handler=unchanged scope=focus-component' \
        'production request-scoped XCB focus with real window lifetime and unrelated Xlib error delivery'
    require_exact_fixed_receipt \
        'X11_THREAD_CONTEXT_NATIVE=pass source=production-owner-and-constructors old=retained-after-thread-exit old_threads=8 corrected_threads=32 unwind_threads=16 contexts=70 constructor_refusals=32 selectors_refused=18 canonical_screens=3 callbacks=paired descriptors=retired scope=native-owner' \
        'production native owner thread-exit/unwind retirement with real X11/XDO contexts'
    require_exact_fixed_receipt \
        'X11_SHM_STATUS_NATIVE=pass request_fault=oversized-query-version server_error=BadLength callers=direct,public repeats=16 cases=32 queries=3 replies=2 protocol_errors=1 recovery=same-connection capture=fresh allocations=retired segments=retired' \
        'production X11 availability probe allocation cleanup and same-connection recovery'
    require_exact_fixed_receipt \
        'X11_CAPTURE_CONSTRUCTION_NATIVE=pass faults=local-attach,removal-pending cause=kernel-invalid-argument callers=direct,public repeats=16 cases=64 rejected_segments=retired xcb_detach=checked survivor=fresh retry=valid pixels=red,blue allocations=retired' \
        'production X11 constructor failure cleanup and independent live capture'
    require_exact_fixed_receipt \
        'X11_SHM_MAPPING_NATIVE=pass callers=direct,public repeats=8 readonly_cases=16 writable_calibrations=2 offsets=first,last readonly_copy=EFAULT control_copy=accepted alias=same-segment pixels=red,blue mapping=retained descriptors=retired segments=retired' \
        'production capture mapping rejects native kernel writes with writable same-segment calibration'
    require_exact_fixed_receipt \
        'X11_CAPTURE_MISSING_NATIVE=pass cause=xcb-discard connection=healthy callers=direct,public repeats=16 cases=32 requests=4 replies=3 missing=1 completion=get-input-focus protocol_errors=0 comparison_on_rejection=none same_capture=recovered pixels=red,blue allocations=retired segments=retired' \
        'production X11 missing-reply failure and same-capture recovery'
    require_exact_fixed_receipt \
        'X11_SETUP_NATIVE=pass received_header=injected rejected_shapes=7 repeats=16 old_cursor=admitted monitor_queries=0 screens=server-real network=none' \
        'production X11 setup-record bounds before monitor requests'
    require_exact_fixed_receipt \
        'X11_LAYOUT_NATIVE=pass xvfb_depths=24,16 stride_16_odd=1284 pixels=actual capture=production-shm public=production-buffer network=none uid=4000 cleanup=joined' \
        'production X11 capture layout and actual pixels'
    require_exact_fixed_receipt \
        'X11_BOUNDS_NATIVE=pass received_header=injected rejected_shapes=7 repeats=32 enumeration=fused public_callers=explicit valid_outputless=injected screens=server-real replies=exact' \
        'production X11 received-reply bounds and finality'
    require_exact_fixed_receipt \
        'X11_ATOM_NAME_NATIVE=pass server=real unnamed=no-query server_nul=truncated received_nul=injected-preserved utf8=preserved non_utf8=lossy iterations=32 replies=exact edition=2018' \
        'production X11 atom name conversion and reply ownership'
    require_exact_fixed_receipt \
        'X11_ATOM_NATIVE=pass server_error=BadAtom iterations=32 replies=exact errors=exact enumeration=fused public_callers=explicit' \
        'production X11 atom query ownership/error finality'
    require_exact_fixed_receipt \
        'X11_DISPLAY_NATIVE=pass source=production-component xcb=real old=refused screens=2 repeat=32 drop=exact query_error=explicit public_callers=executed allocator_reuse=unclaimed network=none uid=4000 cleanup=joined' \
        'production X11 enumeration native A/B'
    require_exact_fixed_receipt \
        'X11_DISPLAY_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined' \
        'X11 enumeration guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'X11 enumeration completion'
elif [ "$MODE" = android-frame-tests ]; then
    require_exact_fixed_receipt \
        'X11_INPUT_RESPONSE_FIXTURE=pass no_input=stable held_key=stable partial_request=stable native_request=advances controls=4 requests=256 carries=16,256 pixels=actual scope=fixture-only' \
        'native input-driven source refuses autonomous and incomplete-input progress'
    require_exact_fixed_receipt \
        'X11_INPUT_RESPONSE_JOINED=pass duplicate_request=refused source=joined xvfb=joined socket=absent' \
        'native input-driven source exact cleanup'
    require_exact_fixed_receipt \
        'X11_INPUT_RESPONSE_UNARMED=pass native_request=ignored pixels=unchanged' \
        'ordinary Full-HD pause remains independent of keyboard traffic'
    require_exact_fixed_receipt \
        'X11_INPUT_RESPONSE_FULL_HD=pass no_input=stable held_key=stable partial_request=stable native_request=advances controls=4 requests=256 carries=16,256 pixels=actual scope=fixture-only' \
        'Full-HD native input-driven source exact advancement'
    require_exact_fixed_receipt \
        'X11_INPUT_RESPONSE_REENTRY=pass request=257 counter=preserved no_input=stable partial_request=stable pixels=actual' \
        'Full-HD input request identity survives animation resumption'
    require_exact_fixed_receipt \
        'X11_INPUT_RESPONSE_FULL_HD_JOINED=pass animation=resumed reentry=accepted incomplete_resume=refused warmup_min_frames=256 source=joined xvfb=joined socket=absent' \
        'Full-HD input-driven source resumption and cleanup'
    mapfile -t frame_source_build < <(/usr/bin/grep -Eo \
        'X11_FRAME_SOURCE_BUILD=pass source_sha256=[0-9a-f]{64} sha256=[0-9a-f]{64} bytes=[1-9][0-9]* copies=2 equality=byte-identical network=none output=private' \
        "$SERIAL_LOG" || true)
    [ "${#frame_source_build[@]}" -eq 1 ] \
        && [[ "${frame_source_build[0]}" == \
             "X11_FRAME_SOURCE_BUILD=pass source_sha256=$(/usr/bin/sha256sum "$SCRIPT_DIR/flutter-peer-source-x11.c" | /usr/bin/awk '{ print $1 }') "* ]] \
        || fail 'independent frame-source build receipt is absent or differs'
    printf '%s\n' "${frame_source_build[0]}"
    mapfile -t frame_native_ab < <(/usr/bin/grep -Eo \
        'ANDROID_FRAME_NATIVE_AB=pass old_predicate=accept new=refuse stale_age_ms=[0-9]+ old_identity=[0-9]+ fresh_identity=[0-9]+ fresh_age_ms=[0-9]+' \
        "$SERIAL_LOG" || true)
    [ "${#frame_native_ab[@]}" -eq 1 ] \
        || fail 'native frame A/B receipt is absent or duplicated'
    printf '%s\n' "${frame_native_ab[0]}"
    mapfile -t frame_x11_build < <(/usr/bin/grep -Eo \
        'ANDROID_FRAME_NATIVE_X11_BUILD copies=2 equal=true controller=compiled sha256=[0-9a-f]{64} bytes=[1-9][0-9]*' \
        "$SERIAL_LOG" || true)
    [ "${#frame_x11_build[@]}" -eq 1 ] \
        || fail 'shared C frame-oracle build receipt is absent or duplicated'
    require_exact_fixed_receipt \
        'X11_OBSERVER_AGE=pass scope=controller-aggregation inputs=synthetic freshness=unchanged' \
        'actual controller-loop age aggregation controls'
    require_exact_fixed_receipt \
        'X11_OBSERVER_PROGRESS=pass cases=8 scope=controller-aggregation inputs=synthetic replay=not-progress increasing=accepted' \
        'actual controller loops require advancing frame counters'
    printf 'X11_OBSERVER_PROGRESS=pass cases=8 scope=controller-aggregation inputs=synthetic replay=not-progress increasing=accepted\n'
    require_exact_fixed_receipt \
        'X11_OBSERVER_GAP=pass cases=4 scope=controller-aggregation inputs=synthetic observation_gap=retained boundary_ms=1000' \
        'actual controller loop preserves gaps before a fresh sample'
    require_exact_fixed_receipt \
        'X11_OBSERVER_DEADLINE=pass cases=4 scope=controller-aggregation inputs=synthetic completion=inside-window-only qualified=preserved' \
        'actual controller loop excludes samples completed outside its observation window'
    require_exact_fixed_receipt \
        'X11_OBSERVER_TAIL=pass cases=4 scope=controller-aggregation inputs=synthetic window_end=checked boundary_ms=1000 qualified=preserved' \
        'actual controller loop checks the remaining window interval'
    require_exact_fixed_receipt \
        'X11_OBSERVER_OVERRUN=pass cases=4 scope=controller-aggregation inputs=synthetic window_end=bounded late_progress=refused' \
        'actual controller loop bounds late-acquisition gaps to its observation window'
    require_exact_fixed_receipt \
        'X11_OBSERVER_CLOCK=pass cases=13 scope=controller-aggregation inputs=synthetic failed=refused backward=refused equal=accepted' \
        'actual controller loops refuse invalid clock observations immediately'
    require_exact_fixed_receipt \
        'X11_SOAK_ACCOUNTING_BASELINE=observed failures=7 controls=3 commit=f1b704e177d2eebb3e97409909dae8cdff8039be controller_sha256=4dac44e4709a163f32afedffd7bde5e2d47ee8bf52c8801ed4048bde3ad3326d' \
        'exact historical long-session loop reproduces seven accounting failures'
    require_exact_fixed_receipt \
        'X11_SOAK_ACCOUNTING=pass cases=10 scope=controller-aggregation inputs=synthetic windows=241 deadline=exclusive tail=bounded clocks=checked' \
        'actual long-session loop accounts for the final interval and deadline'
    require_exact_fixed_receipt \
        'ANDROID_FRAME_NATIVE_X11_CASES=pass full_bits=32 reordered=refused incomplete=refused ambiguous=refused unknown=refused clock=refused mode=refused link=refused fifo=refused history=bounded uncertainty=sticky cleanup=joined' \
        'shared C frame-oracle identity/authority cases'
    require_exact_fixed_receipt \
        'X11_FRAME_NATIVE_GEOMETRY=pass clipped=decoded letterbox=decoded hidden=refused occluded=refused unmapped=refused windows=joined' \
        'shared C visible-pixel geometry cases'
    require_exact_fixed_receipt \
        'ANDROID_FRAME_NATIVE_X11_GEOMETRY_AB=pass old=BadMatch new=decoded display=1280x800 window=1300x740 content=640x480 network=none' \
        'shared C native oversized-window A/B'
    printf 'X11_FRAME_NATIVE_GEOMETRY=pass clipped=decoded letterbox=decoded hidden=refused occluded=refused unmapped=refused windows=joined\n'
    printf 'ANDROID_FRAME_NATIVE_X11_GEOMETRY_AB=pass old=BadMatch new=decoded display=1280x800 window=1300x740 content=640x480 network=none\n'
    mapfile -t frame_x11_ab < <(/usr/bin/grep -Eo \
        'ANDROID_FRAME_NATIVE_X11_AB=pass old_predicate=accept new=refuse old_identity=[0-9]+ fresh_identity=[0-9]+ stale_age_ms=[0-9]+ fresh_age_ms=[0-9]+ late_attach=refused capture=actual-x11' \
        "$SERIAL_LOG" || true)
    [ "${#frame_x11_ab[@]}" -eq 1 ] \
        && [[ "${frame_x11_ab[0]}" =~ old_identity=([0-9]+)\ fresh_identity=([0-9]+)\ stale_age_ms=([0-9]+)\ fresh_age_ms=([0-9]+)\ late_attach= ]] \
        || fail 'shared C native frame A/B receipt is absent, duplicated or malformed'
    [ "${BASH_REMATCH[3]}" -ge 8448 ] && [ "${BASH_REMATCH[4]}" -le 1000 ] \
        && [ "$((${BASH_REMATCH[2]} - ${BASH_REMATCH[1]}))" -ge 256 ] \
        && [ "$((${BASH_REMATCH[2]} - ${BASH_REMATCH[1]}))" -le 264 ] \
        || fail 'shared C native stale/fresh frame measurements differ'
    printf '%s\n' "${frame_x11_build[0]}" "${frame_x11_ab[0]}"
    printf 'ANDROID_FRAME_NATIVE_X11_CASES=pass full_bits=32 reordered=refused incomplete=refused ambiguous=refused unknown=refused clock=refused mode=refused link=refused fifo=refused history=bounded uncertainty=sticky cleanup=joined\n'
    require_exact_fixed_receipt \
        'ANDROID_EMULATOR_FRAME_PARSER_SELF_TEST=pass format=counter32 source=monotonic-publication alias=refused' \
        'Android framebuffer decoder cases'
    require_exact_fixed_receipt \
        'ANDROID_FRAME_NATIVE=pass source=x11 pixels=actual counter=uint32 age=monotonic whole_cycle=refused network=none uid=4000 cleanup=joined' \
        'native source-to-decoder whole-cycle refusal'
    require_exact_fixed_receipt \
        'ANDROID_FRAME_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined' \
        'Android frame-test guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Android frame-test completion'
    printf 'ANDROID_EMULATOR_FRAME_PARSER_SELF_TEST=pass format=counter32 source=monotonic-publication alias=refused\n'
    printf 'ANDROID_FRAME_NATIVE=pass source=x11 pixels=actual counter=uint32 age=monotonic whole_cycle=refused network=none uid=4000 cleanup=joined\n'
    printf 'ANDROID_FRAME_TESTS_VM=pass image=devcheck source=readonly docker=retired containers=joined\n'
elif [ "$MODE" = authority-smoke ]; then
require_exact_fixed_receipt \
    'GITHUB_AUTOMATION_FILESYSTEM=pass cases=59 source=production-cli nodes=regular,symlink,directory,fifo schema=absent cleanup=joined' \
    'GitHub automation production CLI filesystem refusals'
printf 'GITHUB_AUTOMATION_FILESYSTEM=pass cases=59 source=production-cli nodes=regular,symlink,directory,fifo schema=absent cleanup=joined\n'
require_exact_fixed_receipt \
    'RELEASE_TARGET_EPOCH_VM=pass uid=4000 targets=3 refusals=12 unset=android,debian exact=android,debian windows_build=unexecuted artifact=unexecuted' \
    'release target epoch admission'
printf 'RELEASE_TARGET_EPOCH_VM=pass uid=4000 targets=3 refusals=12 unset=android,debian exact=android,debian windows_build=unexecuted artifact=unexecuted\n'
require_exact_fixed_receipt \
    'VERIFIER_VM_ARTIFACT_PUBLICATION=pass android_pair=atomic checksums=both tamper=refused cleanup=joined' \
    'numeric-nonroot Android pair publication filesystem cases'
printf 'VERIFIER_VM_ARTIFACT_PUBLICATION=pass android_pair=atomic checksums=both tamper=refused cleanup=joined\n'
require_exact_fixed_receipt \
    'VERIFIER_VM_RUN_ADMISSION=pass retained=refused file=refused symlink=refused lock=refused unsafe=refused concurrent=16 winners=1 overlap=2 writer=alone cross_root_marker=refused active_lock=retained engine_capsule=refused cleanup=joined' \
    'verifier-VM run admission result'
printf 'VERIFIER_VM_RUN_ADMISSION=pass retained=refused file=refused symlink=refused lock=refused unsafe=refused concurrent=16 winners=1 overlap=2 writer=alone cross_root_marker=refused active_lock=retained engine_capsule=refused cleanup=joined\n'
for entry in smoke-verifier-vm-authority online-fetch-vm; do
    require_exact_fixed_receipt \
        "VERIFIER_VM_LISTENER_INVENTORY_NATIVE=pass entry=$entry families=ipv4,ipv6 protocols=tcp,udp paired_ports=2 additions=4 queue_changes=4 inventory=stable uid=nonroot cleanup=joined" \
        "$entry native listener inventory result"
done
require_exact_fixed_receipt \
    'ANDROID_PEER_ARTIFACT=pass fixture=system-elf files=7 cases=22 publication=noclobber admission=exact execution=guest-only cleanup=joined' \
    'Android peer artifact authority result'
printf 'ANDROID_PEER_ARTIFACT=pass fixture=system-elf files=7 cases=22 publication=noclobber admission=exact execution=guest-only cleanup=joined\n'
require_exact_fixed_receipt \
    'ANDROID_RUNTIME_PROGRESS_TEST=pass old=buffered new=before-eof diagnostics=filtered cardinality=1 children=joined' \
    'Android runtime progress ordering result'
printf 'ANDROID_RUNTIME_PROGRESS_TEST=pass old=buffered new=before-eof diagnostics=filtered cardinality=1 children=joined\n'
/usr/bin/grep -Fq \
    "VERIFIER_VM_AUTHORITY_SMOKE=pass guest=debian-12 kernel=$VERIFIER_VM_KERNEL_RELEASE direct_boot=on boot_masks=on docker=$VERIFIER_VM_DOCKER_VERSION vm_network=none daemon_bridge=none daemon_forwarding=off daemon_firewall=off inner_uid=4000 inner_network=none inner_root=readonly inner_caps=none inner_nnp=on inner_seccomp=filter inner_apparmor=docker-default" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'guest authority result marker is absent'; }
/usr/bin/grep -Fq \
    "VERIFIER_VM_ENTRY_AUTHORITY=pass uid=4000 gid=4000 network=none docker=$VERIFIER_VM_DOCKER_VERSION channel=guest-unix peer=pid-bound config=root-readonly daemon=vm-root" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'guest verifier-entry authority marker is absent'; }
/usr/bin/grep -Fq \
    "VERIFIER_VM_MAIN_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused nofile=524544 workspace_fixtures=actual workspace_cleanup=joined" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'main verifier exact-entry result marker is absent'; }
if [ "$MODE" = authority-smoke ]; then
    require_exact_fixed_receipt \
        'WINDOWS_PRESENTATION_ENTRY=pass root=refused foreign=refused nofile=refused workload=unexecuted' \
        'Windows presentation entry refusals'
fi
/usr/bin/grep -Fq \
    "VERIFIER_VM_FRB_ENTRY=pass uid=4000 gid=4000 foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION prepost=replayed" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'FRB verifier-VM entry result marker is absent'; }
/usr/bin/grep -Fq \
    "VERIFIER_VM_DART_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION prepost=replayed frb=chained" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Dart verifier-VM entry result marker is absent'; }
/usr/bin/grep -Fq \
    'VERIFIER_VM_RELEASE_PARENT_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused parent_docker=absent cleanup=descriptor-bound children=vm-only' \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'release-parent verifier-VM entry marker is absent'; }
printf 'VERIFIER_VM_RELEASE_PARENT_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused parent_docker=absent cleanup=descriptor-bound children=vm-only\n'
/usr/bin/grep -Fq \
    'VERIFIER_VM_RELEASE_WORKSPACE_RUNTIME=pass uid=4000 gid=4000 root=refused foreign=refused network=none release=actual reset=actual publisher=actual closure=actual cleanup=joined' \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'release-workspace runtime marker is absent'; }
printf 'VERIFIER_VM_RELEASE_WORKSPACE_RUNTIME=pass uid=4000 gid=4000 root=refused foreign=refused network=none release=actual reset=actual publisher=actual closure=actual cleanup=joined\n'
/usr/bin/grep -Fq \
    "VERIFIER_VM_APPLE_CHECK_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused caller=refused docker=$VERIFIER_VM_DOCKER_VERSION prepost=replayed workload=unexecuted" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Apple-check verifier-VM entry marker is absent'; }
printf 'VERIFIER_VM_APPLE_CHECK_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused caller=refused docker=%s prepost=replayed workload=unexecuted\n' \
    "$VERIFIER_VM_DOCKER_VERSION"
/usr/bin/grep -Fq \
    "VERIFIER_VM_FLUTTER_PEER_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused caller=refused docker=$VERIFIER_VM_DOCKER_VERSION prepost=replayed workload=unexecuted" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Flutter full-peer verifier-VM entry marker is absent'; }
printf 'VERIFIER_VM_FLUTTER_PEER_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused caller=refused docker=%s prepost=replayed workload=unexecuted\n' \
    "$VERIFIER_VM_DOCKER_VERSION"
/usr/bin/grep -Fq \
    "VERIFIER_VM_SMOKE_SERVER_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION prepost=replayed" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'server-smoke verifier-VM entry result marker is absent'; }
printf 'VERIFIER_VM_SMOKE_SERVER_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=%s prepost=replayed\n' \
    "$VERIFIER_VM_DOCKER_VERSION"
require_exact_fixed_receipt \
    'VERIFIER_VM_SMOKE_ROOT_MODE_REFUSAL=pass uid=4000 gid=4000 status=2 workspace=unchanged containers=unchanged product=not-entered' \
    'retired privileged-container smoke argument refusal'
printf 'VERIFIER_VM_SMOKE_ROOT_MODE_REFUSAL=pass uid=4000 gid=4000 status=2 workspace=unchanged containers=unchanged product=not-entered\n'
require_exact_fixed_receipt \
    'VERIFIER_VM_SMOKE_SOURCE_GATE=pass uid=4000 gate=focused native_acceptance=separate' \
    'focused smoke and release-dispatch source invariants'
printf 'VERIFIER_VM_SMOKE_SOURCE_GATE=pass uid=4000 gate=focused native_acceptance=separate\n'
require_exact_fixed_receipt \
    'VERIFIER_VM_WINDOWS_DACL_SOURCE_GATE=pass uid=4000 scope=supplementary native_windows=unexecuted' \
    'supplementary Windows pipe source invariants'
require_exact_fixed_receipt \
    'VERIFIER_VM_SMOKE_INPUT_SELECTION=pass uid=4000 cases=10 source=production-block canonical=online/inputs legacy=ignored symlinks=refused delimiters=refused xvfb=required product=unexecuted' \
    'production smoke input selection filesystem cases'
require_exact_fixed_receipt \
    'VERIFIER_VM_SMOKE_INPUT_MOUNT=pass uid=4000 canonical=direct legacy=absent write=denied network=none image=authority-fixture product=unexecuted' \
    'selected canonical smoke input read-only mount'
require_exact_fixed_receipt \
    'VERIFIER_VM_SMOKE_INPUT_CLEANUP=pass fixture=absent containers=joined' \
    'smoke input fixture and container cleanup'
/usr/bin/grep -Fq \
    "VERIFIER_VM_DART_AUDIT_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION prepost=replayed" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Dart-audit verifier-VM entry result marker is absent'; }
printf 'VERIFIER_VM_DART_AUDIT_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=%s prepost=replayed\n' \
    "$VERIFIER_VM_DOCKER_VERSION"
/usr/bin/grep -Fq 'VERIFIER_VM_DART_AUDIT_SOURCE_GATE=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Dart-audit compact source-gate marker is absent'; }
printf 'VERIFIER_VM_DART_AUDIT_SOURCE_GATE=pass\n'
/usr/bin/grep -Fq 'VERIFIER_VM_DART_AUDIT_RESULT_GATE=pass decisions=31' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Dart-audit result-behavior marker is absent'; }
printf 'VERIFIER_VM_DART_AUDIT_RESULT_GATE=pass decisions=31\n'
/usr/bin/grep -Fq \
    "VERIFIER_VM_RUST_AUDIT_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION prepost=replayed" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Rust-audit verifier-VM entry result marker is absent'; }
printf 'VERIFIER_VM_RUST_AUDIT_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=%s prepost=replayed\n' \
    "$VERIFIER_VM_DOCKER_VERSION"
/usr/bin/grep -Fq 'VERIFIER_VM_RUST_AUDIT_SOURCE_GATE=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Rust-audit compact source-gate marker is absent'; }
printf 'VERIFIER_VM_RUST_AUDIT_SOURCE_GATE=pass\n'
/usr/bin/grep -Fq 'VERIFIER_VM_RUST_AUDIT_RESULT_GATE=pass decisions=20' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Rust-audit result-behavior marker is absent'; }
printf 'VERIFIER_VM_RUST_AUDIT_RESULT_GATE=pass decisions=20\n'
/usr/bin/grep -Fq \
    "VERIFIER_VM_ANDROID_KEYSTORE_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION prepost=replayed identity=untouched" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Android-keystore verifier-VM entry marker is absent'; }
printf 'VERIFIER_VM_ANDROID_KEYSTORE_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=%s prepost=replayed identity=untouched\n' \
    "$VERIFIER_VM_DOCKER_VERSION"
/usr/bin/grep -Fq 'VERIFIER_VM_ANDROID_KEYSTORE_SOURCE_GATE=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Android-keystore compact source-gate marker is absent'; }
printf 'VERIFIER_VM_ANDROID_KEYSTORE_SOURCE_GATE=pass\n'
require_exact_fixed_receipt \
    "VERIFIER_VM_ANDROID_BUILDER_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION prepost=replayed profile=android-compiler runtime=real epoch=$SOURCE_DATE_EPOCH_PIN source=private-fixture-only signing=untouched output=untouched workload=unexecuted cleanup=joined" \
    'Android compiler production environment'
printf 'VERIFIER_VM_ANDROID_BUILDER_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=%s prepost=replayed profile=android-compiler runtime=real epoch=%s source=private-fixture-only signing=untouched output=untouched workload=unexecuted cleanup=joined\n' \
    "$VERIFIER_VM_DOCKER_VERSION" "$SOURCE_DATE_EPOCH_PIN"
/usr/bin/grep -Fq 'VERIFIER_VM_ANDROID_BUILDER_SOURCE_GATE=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Android-builder compact source-gate marker is absent'; }
printf 'VERIFIER_VM_ANDROID_BUILDER_SOURCE_GATE=pass\n'
/usr/bin/grep -Fq 'VERIFIER_VM_ANDROID_IMAGE_SOURCE_GATE=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Android image compact source-gate marker is absent'; }
printf 'VERIFIER_VM_ANDROID_IMAGE_SOURCE_GATE=pass\n'
/usr/bin/grep -Fq 'VERIFIER_VM_DEB_IMAGE_SOURCE_GATE=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Debian image compact source-gate marker is absent'; }
printf 'VERIFIER_VM_DEB_IMAGE_SOURCE_GATE=pass\n'
/usr/bin/grep -Fq 'VERIFIER_VM_DEBIAN_BUILDER_SOURCE_GATE=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Debian builder compact source-gate marker is absent'; }
printf 'VERIFIER_VM_DEBIAN_BUILDER_SOURCE_GATE=pass\n'
/usr/bin/grep -Fq \
    "VERIFIER_VM_DEBIAN_BUILDER_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION profile=debian-compiler runtime=real source=private-fixture-only online=unchanged workload=unexecuted cleanup=joined" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Debian builder verifier-VM runtime marker is absent'; }
printf 'VERIFIER_VM_DEBIAN_BUILDER_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=%s profile=debian-compiler runtime=real source=private-fixture-only online=unchanged workload=unexecuted cleanup=joined\n' \
    "$VERIFIER_VM_DOCKER_VERSION"
/usr/bin/grep -Fq \
    "VERIFIER_VM_SYSTEMD_LIBS_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION profile=debian-systemd-runtime-libs runtime=real input=private-fixture-only workload=unexecuted cleanup=joined" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'systemd runtime-library verifier-VM marker is absent'; }
printf 'VERIFIER_VM_SYSTEMD_LIBS_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=%s profile=debian-systemd-runtime-libs runtime=real input=private-fixture-only workload=unexecuted cleanup=joined\n' \
    "$VERIFIER_VM_DOCKER_VERSION"
/usr/bin/grep -Fq 'VERIFIER_VM_WIN_HELPER_IMAGE_SOURCE_GATE=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Windows helper image compact source-gate marker is absent'; }
printf 'VERIFIER_VM_WIN_HELPER_IMAGE_SOURCE_GATE=pass\n'
/usr/bin/grep -Fq 'VERIFIER_VM_WINDOWS_HELPER_SOURCE_GATE=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Windows helper compact source-gate marker is absent'; }
printf 'VERIFIER_VM_WINDOWS_HELPER_SOURCE_GATE=pass\n'
/usr/bin/grep -Fq \
    'WINDOWS_HELPER_VM_RUNTIME=pass uid=4000 gid=4000 decisions=8 profile=small docker=real cleanup=joined' \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Windows helper runtime marker is absent'; }
printf 'WINDOWS_HELPER_VM_RUNTIME=pass uid=4000 gid=4000 decisions=8 profile=small docker=real cleanup=joined\n'
/usr/bin/grep -Fq 'VERIFIER_VM_ANDROID_GRADLE_SOURCE_GATE=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Android Gradle compact source-gate marker is absent'; }
printf 'VERIFIER_VM_ANDROID_GRADLE_SOURCE_GATE=pass\n'
/usr/bin/grep -Fq \
    "VERIFIER_VM_ANDROID_GRADLE_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION profiles=mount-rejection,semantics runtime=real source=untouched online=untouched gradle=unexecuted cleanup=joined" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Android Gradle verifier-VM runtime marker is absent'; }
printf 'VERIFIER_VM_ANDROID_GRADLE_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=%s profiles=mount-rejection,semantics runtime=real source=untouched online=untouched gradle=unexecuted cleanup=joined\n' \
    "$VERIFIER_VM_DOCKER_VERSION"
/usr/bin/grep -Fq \
    'VERIFIER_VM_APPLE_TOOLCHAIN_RELEASE=pass uid=4000 gid=4000 network=none' \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Apple toolchain release-helper behavior marker is absent'; }
printf 'VERIFIER_VM_APPLE_TOOLCHAIN_RELEASE=pass uid=4000 gid=4000 network=none\n'
/usr/bin/grep -Fq \
    'VERIFIER_VM_OFFLINE_IMAGE_PROVENANCE=pass uid=4000 gid=4000 android_decisions=40 debian_decisions=9 windows_decisions=22' \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'offline image-provenance behavior marker is absent'; }
printf 'VERIFIER_VM_OFFLINE_IMAGE_PROVENANCE=pass uid=4000 gid=4000 android_decisions=40 debian_decisions=9 windows_decisions=22\n'
/usr/bin/grep -Fq \
    'VERIFIER_VM_ONLINE_GRADLE_SOURCE_GATE=pass uid=4000 gid=4000' \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'online Gradle source-gate marker is absent'; }
printf 'VERIFIER_VM_ONLINE_GRADLE_SOURCE_GATE=pass uid=4000 gid=4000\n'
/usr/bin/grep -Fq \
    'VERIFIER_VM_ONLINE_FETCH_SOURCE_GATE=pass uid=4000 gid=4000' \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'online-fetch source-gate marker is absent'; }
printf 'VERIFIER_VM_ONLINE_FETCH_SOURCE_GATE=pass uid=4000 gid=4000\n'
/usr/bin/grep -Fq \
    'VERIFIER_VM_ONLINE_REPLACEMENT_FINALITY=pass uid=4000 gid=4000 pub_cache=actual gradle=actual residue=absent recovery=replaced-staged' \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'online replacement-finality behavior marker is absent'; }
printf 'VERIFIER_VM_ONLINE_REPLACEMENT_FINALITY=pass uid=4000 gid=4000 pub_cache=actual gradle=actual residue=absent recovery=replaced-staged\n'
/usr/bin/grep -Fq \
    "VERIFIER_VM_ANDROID_RUST_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=$VERIFIER_VM_DOCKER_VERSION prepost=replayed source=untouched online=untouched workload=unexecuted" \
    "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'Android-Rust verifier-VM entry marker is absent'; }
printf 'VERIFIER_VM_ANDROID_RUST_ENTRY=pass uid=4000 gid=4000 root=refused foreign=refused docker=%s prepost=replayed source=untouched online=untouched workload=unexecuted\n' \
    "$VERIFIER_VM_DOCKER_VERSION"
/usr/bin/grep -Fq 'VERIFIER_VM_CLOUD_INIT=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'cloud-init completion marker is absent'; }
elif [ "$MODE" = hbb-common-fs ]; then
    hbb_image_index=$DEB_BUILDER_IMAGE_ID
    hbb_image_config=$DEB_BUILDER_CONFIG_ID
    hbb_receipt_kind=HBB_COMMON_FS_VM
    hbb_receipt_scope='root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined'
    if [ "$HBB_FUSE_READ_TESTS" -eq 1 ]; then
        hbb_receipt_kind=FUSE_READ_COMPONENT_VM
        hbb_receipt_scope='root=readonly caps=none nnp=on apparmor=docker-default snapshot=readonly mounted_fuse=unexecuted cleanup=joined'
    elif [ "$HBB_SEND_DIGEST_TESTS" -eq 1 ]; then
        hbb_receipt_kind=FILE_SEND_DIGEST_VM
        hbb_receipt_scope='root=readonly caps=none nnp=on apparmor=docker-default scope=transfer-resume-and-send-admission cleanup=joined'
    elif [ "$RUST_TEST_PROFILE" = file-metadata ]; then
        hbb_receipt_kind=FILE_METADATA_VM
    elif [ "$RUST_TEST_PROFILE" = writer-retirement ]; then
        hbb_receipt_kind=WRITER_RETIREMENT_VM
    elif [ "$RUST_TEST_PROFILE" = version-number ]; then
        hbb_receipt_kind=VERSION_NUMBER_VM
    elif [ "$RUST_TEST_PROFILE" = nfc-conformance ]; then
        hbb_receipt_kind=NFC_CONFORMANCE_VM
    elif [ "$RUST_TEST_PROFILE" = prs-derivation ]; then
        hbb_receipt_kind=PRS_DERIVATION_VM
    elif [ "$RUST_TEST_PROFILE" = guess-limiter ]; then
        hbb_receipt_kind=GUESS_LIMITER_VM
    elif [ "$RUST_TEST_PROFILE" = config-options ]; then
        hbb_receipt_kind=CONFIG_OPTIONS_VM
    elif [ "$RUST_TEST_PROFILE" = compression ]; then
        hbb_receipt_kind=COMPRESSION_VM
    elif [ "$RUST_TEST_PROFILE" = file-logging ]; then
        hbb_receipt_kind=FILE_LOGGING_VM
    elif [ "$RUST_TEST_PROFILE" = file-send-log ]; then
        hbb_receipt_kind=FILE_SEND_LOG_VM
    elif [ "$RUST_TEST_PROFILE" = protobuf-parser ]; then
        hbb_receipt_kind=PROTOBUF_PARSER_VM
    elif [ "$RUST_TEST_PROFILE" = tcp-key-transition ]; then
        hbb_receipt_kind=TCP_KEY_TRANSITION_VM
    fi
    if [ "$HBB_LOGIND_NATIVE" -eq 1 ]; then
        hbb_image_index=$DEV_CHECK_IMAGE_ID
        hbb_image_config=$DEV_CHECK_IMAGE_CONFIG_ID
    fi
    mapfile -t hbb_common_fs_receipts < <(
        /usr/bin/grep -Eo \
            "$hbb_receipt_kind=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=[1-9][0-9]* artifact_sha256=[0-9a-f]{64} rust=1\\.75\\.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 builder_index=$hbb_image_index builder_runtime=$hbb_image_config uid=1000 gid=1000 vm_network=none container_network=none $hbb_receipt_scope" \
            "$SERIAL_LOG" || true
    )
    [ "${#hbb_common_fs_receipts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fo "$hbb_receipt_kind=" "$SERIAL_LOG" | /usr/bin/wc -l)" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'focused hbb_common filesystem test receipt is absent, malformed or duplicated'; }
    HBB_COMMON_FS_ARTIFACT_SHA256=${hbb_common_fs_receipts[0]#*artifact_sha256=}
    HBB_COMMON_FS_ARTIFACT_SHA256=${HBB_COMMON_FS_ARTIFACT_SHA256%% *}
    printf '%s\n' "${hbb_common_fs_receipts[0]}"
    if [ "$RUST_TEST_PROFILE" = file-metadata ]; then
        mapfile -t receive_native_receipts < <(
            /usr/bin/grep -Eo \
                "RECEIVE_NATIVE_AUTHORITY_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE artifact_sha256=[0-9a-f]{64} source_sha256=[0-9a-f]{64} cases=45 actors=22 receiver_uid=0 actor_uid=4001 scope=production-library installed=unexecuted vm_network=none children=joined fixture=retired" \
                "$SERIAL_LOG" || true
        )
        [ "${#receive_native_receipts[@]}" -eq 1 ] \
            && [ "$(/usr/bin/grep -Fc 'RECEIVE_NATIVE_AUTHORITY_VM=' "$SERIAL_LOG")" -eq 1 ] \
            || fail 'root/ordinary-user receive authority receipt is absent or duplicated'
        require_exact_fixed_receipt "${receive_native_receipts[0]}" 'root/ordinary-user receive authority'
        printf '%s\n' "${receive_native_receipts[0]}"
    fi
    if [ "$RUST_TEST_PROFILE" = compression ]; then
        require_exact_fixed_receipt \
            'DECOMPRESSION_INPUT=pass paths=2 sizes=3 healthy=6 refused=6 probe=SIGABRT children=joined' \
            'slice decoder existing input storage'
    fi
    if [ "$RUST_TEST_PROFILE" = version-number ]; then
        require_exact_fixed_receipt \
            "VERSION_NUMBER_PROFILE=pass opt_level=3 overflow_checks=false debug_assertions=false artifact_sha256=$HBB_COMMON_FS_ARTIFACT_SHA256" \
            'optimized peer version compiler profile'
        require_exact_fixed_receipt \
            'VERSION_NUMBER_RANGE=observed cases=7 mismatches=0 controls=14' \
            'optimized peer version arithmetic'
    fi
    if [ "$HBB_LOGIND_NATIVE" -eq 0 ] && [ "$HBB_FUSE_READ_TESTS" -eq 0 ] && [ "$HBB_SEND_DIGEST_TESTS" -eq 0 ] && [ "$RUST_TEST_PROFILE" != file-metadata ] && [ "$RUST_TEST_PROFILE" != writer-retirement ] && [ "$RUST_TEST_PROFILE" != version-number ] && [ "$RUST_TEST_PROFILE" != nfc-conformance ] && [ "$RUST_TEST_PROFILE" != prs-derivation ] && [ "$RUST_TEST_PROFILE" != guess-limiter ] && [ "$RUST_TEST_PROFILE" != config-options ] && [ "$RUST_TEST_PROFILE" != compression ] && [ "$RUST_TEST_PROFILE" != file-logging ] && [ "$RUST_TEST_PROFILE" != file-send-log ] && [ "$RUST_TEST_PROFILE" != protobuf-parser ] && [ "$RUST_TEST_PROFILE" != tcp-key-transition ]; then
        mapfile -t peer_probe_artifacts < <(
            /usr/bin/grep -Eo 'FILE_PEER_PROBE_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/examples/probe_client-[0-9a-f]{16} tests=5 unchanged=before-after' "$SERIAL_LOG"
        )
        [ "${#peer_probe_artifacts[@]}" -eq 1 ] \
            && [ "$(/usr/bin/grep -Fo 'FILE_PEER_PROBE_ARTIFACT=' "$SERIAL_LOG" | /usr/bin/wc -l)" -eq 1 ] \
            || fail 'file-peer probe artifact receipt differs'
        printf '%s\n' "${peer_probe_artifacts[0]}"
    fi
    if [ "$HBB_LOGIND_NATIVE" -eq 1 ]; then
        require_exact_fixed_receipt \
            "LINUX_LOGINCTL_NATIVE=pass cases=7 artifact_sha256=$HBB_COMMON_FS_ARTIFACT_SHA256 fixture=systemd-pam scope=logind-session-selection installed=unexecuted uid=1000 caps=none nnp=on cleanup=joined" \
            'native Linux logind session-selection receipt'
    fi
    if [ "$HBB_CONFIG_NATIVE" -eq 1 ]; then
        require_exact_fixed_receipt \
            "LINUX_SERVICE_CONFIG_NATIVE=pass cases=6 artifact_sha256=$HBB_COMMON_FS_ARTIFACT_SHA256 scope=configuration-root installed=unexecuted caps=none nnp=on cleanup=joined" \
            'native Linux service configuration-root receipt'
    fi
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused Rust-test cloud-init completion marker'
elif [ "$MODE" = cpace-recovery-tests ]; then
    mapfile -t cpace_wire_artifacts < <(
        /usr/bin/grep -Eo 'CPACE_WIRE_ARTIFACT=pass sha256=[0-9a-f]{64} tests=20 unchanged=before-after' "$SERIAL_LOG"
    )
    [ "${#cpace_wire_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fo 'CPACE_WIRE_ARTIFACT=' "$SERIAL_LOG" | /usr/bin/wc -l)" -eq 1 ] \
        || fail 'CPace wire artifact receipt is absent, malformed or duplicated'
    printf '%s\n' "${cpace_wire_artifacts[0]}"
    require_exact_fixed_receipt \
        'CPACE_PENDING_READ_CANCEL=pass stages=3 partial_socket_bytes=9 recv_counter=2' \
        'actual pending TCP-read cancellation and exact recovery'
    require_exact_fixed_receipt \
        "CPACE_RECOVERY_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=61 rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused CPace recovery receipt'
    require_exact_fixed_receipt \
        'TCP_FRAMING_API=pass tests=5 compile_pass=1 compile_fail=4 rustdoc=1.75.0 transport_artifact_unchanged=true' \
        'framing API compiler acceptance/refusal'
    mapfile -t transport_artifacts < <(
        /usr/bin/grep -Eo 'TCP_TRANSPORT_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/hbb_common-[0-9a-f]{16} tests=36 unchanged=before-between-after' "$SERIAL_LOG"
    )
    [ "${#transport_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fo 'TCP_TRANSPORT_ARTIFACT=' "$SERIAL_LOG" | /usr/bin/wc -l)" -eq 1 ] \
        || fail 'transport library artifact receipt differs'
    printf '%s\n' "${transport_artifacts[0]}"
    for transport_case in reset cancel; do
        require_exact_fixed_receipt \
            "WRITER_BUFFER_LIFETIME=observed case=$transport_case partial_write=true blocked=true control_read=true writer_joined=true permits_returned=true stream_buffer_retired=true owner_drop_control=true" \
            'actual TCP write-buffer retirement'
    done
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused CPace recovery cloud-init completion marker'
elif [ "$MODE" = linux-pa-authority-tests ]; then
    if [ "$LINUX_PA_PLAYBACK" -eq 1 ]; then
        require_exact_fixed_receipt \
            "LINUX_PA_PLAYBACK_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=2 rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID pa_candidate=$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256 scope=production-audio-handler native=setup-write-decode-finality vm_network=none container_network=none uid=1000 gid=1000 source=readonly cleanup=joined" \
            'native Linux playback finality receipt'
        require_exact_fixed_receipt \
            'PA_PLAYBACK_BASELINE=pass old_exit=101 failed_tests=2 block_sha256=402f1f1ec861a8e9fac810e30072f70a6fbeffa0d2d0a3f62c2c4b366d7d4db5' \
            'old native playback resource failures'
        require_exact_fixed_receipt 'PA_PLAYBACK_NATIVE=pass daemon=16.1 playback=null-sink network=none uid=1000 cleanup=joined' \
            'native playback daemon retirement'
    else
    require_exact_fixed_receipt \
        "LINUX_PA_AUTHORITY_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=18 rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID pa_candidate=$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256 pa_native=monitor-capture-revocation-and-same-uid-peer-refusal uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused Linux PulseAudio authority receipt'
    fi
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused Linux PulseAudio authority cloud-init completion marker'
elif [ "$MODE" = linux-ipc-parent-tests ]; then
    mapfile -t ipc_parent_artifacts < <(
        /usr/bin/grep -Eo 'LINUX_IPC_PARENT_NATIVE=pass cases=14 artifact_sha256=[0-9a-f]{64}' "$SERIAL_LOG"
    )
    [ "${#ipc_parent_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fo 'LINUX_IPC_PARENT_NATIVE=' "$SERIAL_LOG" | /usr/bin/wc -l)" -eq 1 ] \
        || fail 'IPC parent native artifact receipt differs'
    IPC_PARENT_ARTIFACT_SHA256=${ipc_parent_artifacts[0]##*=}
    mapfile -t ipc_listener_artifacts < <(
        /usr/bin/grep -Eo 'LINUX_IPC_LISTENER_NATIVE=pass cases=264 failures=0 artifact_sha256=[0-9a-f]{64} cleanup=joined' "$SERIAL_LOG"
    )
    [ "${#ipc_listener_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fo 'LINUX_IPC_LISTENER_NATIVE=' "$SERIAL_LOG" | /usr/bin/wc -l)" -eq 1 ] \
        || fail 'IPC listener native receipt differs'
    require_exact_fixed_receipt \
        "${ipc_parent_artifacts[0]} receiver_uid=0 actors=4001,4002 source=production-functions installed=unexecuted cleanup=joined" \
        'IPC parent native authority and cleanup'
    require_exact_fixed_receipt \
        "LINUX_IPC_PARENT_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE artifact_sha256=$IPC_PARENT_ARTIFACT_SHA256 cases=14 vm_network=none source=readonly cleanup=joined" \
        'IPC parent source-bound guest completion'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'IPC parent cloud-init completion'
elif [ "$MODE" = linux-systemd-notification-tests ]; then
    mapfile -t notification_artifacts < <(
        /usr/bin/grep -Eo \
            "LINUX_NOTIFICATION_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=5 artifact_sha256=[0-9a-f]{64}" \
            "$SERIAL_LOG" || true
    )
    [ "${#notification_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fo 'LINUX_NOTIFICATION_VM=' "$SERIAL_LOG" | /usr/bin/wc -l)" -eq 1 ] \
        || fail 'Linux notification artifact receipt differs'
    NOTIFICATION_ARTIFACT_SHA256=${notification_artifacts[0]##*=}
    require_exact_fixed_receipt \
        "${notification_artifacts[0]} target=linux-x86_64 scope=production-notification-kernel-datagrams rust=1.75.0 edition=2021 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused Linux notification receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'notification cloud-init completion'
elif [ "$MODE" = linux-service-uid-tests ]; then
    mapfile -t uid_policy_artifacts < <(
        /usr/bin/grep -Eo \
            "LINUX_SERVICE_UID_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=[1-9][0-9]* artifact_sha256=[0-9a-f]{64}" \
            "$SERIAL_LOG" || true
    )
    [ "${#uid_policy_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fo 'LINUX_SERVICE_UID_VM=' "$SERIAL_LOG" | /usr/bin/wc -l)" -eq 1 ] \
        || fail 'Linux UID-policy artifact receipt is absent, malformed or duplicated'
    UID_POLICY_ARTIFACT_SHA256=${uid_policy_artifacts[0]##*=}
    require_exact_fixed_receipt \
        "${uid_policy_artifacts[0]} target=linux-x86_64 scope=production-uid-policy-and-extracted-helper-selectors-and-kernel-identity-and-service-child-lifetime rust=1.75.0 edition=2021 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused Linux UID-policy receipt'
    require_exact_fixed_receipt 'LINUX_KERNEL_UID=pass cases=2 children=joined principal=effective' \
        'Linux nondumpable process principal'
    require_exact_fixed_receipt \
        'LINUX_KERNEL_LIFETIME=pass live=preserved stopped=preserved zombie=refused reaped=refused children=joined' \
        'Linux live process identity'
    require_exact_fixed_receipt \
        'LINUX_KERNEL_GROUP=pass exited_leader=preserved exited_group=refused children=joined descriptors=retired' \
        'Linux thread-group identity and descriptor lifetime'
    require_exact_fixed_receipt \
        'LINUX_KERNEL_ARGV=pass cases=35 layouts=7 ordinary=7 empty_name=7 extra_empty=21 source=procfs children=joined' \
        'Linux exact command-line argument positions and process roles'
    require_exact_fixed_receipt \
        'LINUX_KERNEL_ARGV_BOUNDS=pass controls=7 refusals=3 children=10 max_argc=3 max_bytes=393216 source=procfs children_state=joined' \
        'Linux process-role command-line resource bounds'
    require_exact_fixed_receipt \
        'LINUX_KERNEL_ARGV_BYTES=pass layouts=7 children=14 mutations=7 snapshots=21 invalid_bytes=preserved unicode=distinct children_state=joined' \
        'Linux same-process raw command-line identity and Unicode separation'
    require_exact_fixed_receipt \
        'LINUX_KERNEL_ENV=pass invalid_reads=2 snapshots_refused=2 controls=5 children=6 mutation=kernel-observed children_state=joined' \
        'Linux role environment refusal and exact valid values'
    require_exact_fixed_receipt \
        'LINUX_KERNEL_CHILD_ROLE=pass cases=8 ordinary=1 empty_name=1 extra_empty=4 wrong_role=2 children=joined' \
        'Linux retained service child exact argument positions'
    require_exact_fixed_receipt \
        'LINUX_KERNEL_ENV_DUP=pass duplicate_cases=10 healthy=2 children=12 entries=kernel-observed selected_only=true children_state=joined' \
        'Linux unique authority environment values'
    require_exact_fixed_receipt \
        'LINUX_KERNEL_COMM=pass cases=8 healthy=4 invalid_utf8=4 unicode_truncation=observed identity=preserved parent=preserved children=joined' \
        'Linux task-name bytes and numeric process identity'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused Linux UID-policy cloud-init completion marker'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = input-lifetime ]; then
    mapfile -t input_lifetime_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'INPUT_LIFETIME_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=3 process_exit_cases=4 unchanged=before-after$'
    )
    [ "${#input_lifetime_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'INPUT_LIFETIME_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'native input-lifetime artifact receipt differs'
    input_lifetime_before=${input_lifetime_artifacts[0]/INPUT_LIFETIME_ARTIFACT=pass /INPUT_LIFETIME_ARTIFACT_BEFORE=}
    input_lifetime_before=${input_lifetime_before% tests=3 process_exit_cases=4 unchanged=before-after}
    require_exact_fixed_receipt "$input_lifetime_before" 'input-lifetime artifact before execution'
    mapfile -t input_lifetime_providers < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'INPUT_LIFETIME_PROVIDER=observed sha256=[0-9a-f]{64} unchanged=before-after path=/usr/lib/rustdesk-fork/libxdo.so.3$'
    )
    [ "${#input_lifetime_providers[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'INPUT_LIFETIME_PROVIDER=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'executed input provider receipt differs'
    input_lifetime_provider_sha=${input_lifetime_providers[0]#INPUT_LIFETIME_PROVIDER=observed sha256=}
    input_lifetime_provider_sha=${input_lifetime_provider_sha%% *}
    require_exact_fixed_receipt \
        "INPUT_LIFETIME_PROVIDER_PREPARED=pass sha256=$input_lifetime_provider_sha root=disposable-guest-only execution=nonroot fixed_path=/usr/lib/rustdesk-fork/libxdo.so.3" \
        'prepared/executed input provider identity'
    for input_lifetime_fault in map key; do
        require_exact_fixed_receipt \
            "INPUT_LIFETIME_NATIVE=pass fault=$input_lifetime_fault generations=16 workers=2 producer=typed-queue worker=production loader=protected keys=exact-owner foreign=preserved pending=retired mapping=restored child_before_display=true descriptors=retired tasks=retired network_auth=false" \
            'native input-worker and text ownership retirement'
    done
    require_exact_fixed_receipt \
        'CURSOR_RECORDER_NATIVE=pass generations=32 producer=authenticated-resource-admission query=native-x11 sharing=one-worker retirement=exact-join successor=blocked-until-tls-drop position=observed invalidation=before-finality admission=reserved-before-await collision=refused cancel=joined reuse=current cm=unpublished descriptors=retired tasks=retired network_auth=false' \
        'native cursor-recorder ownership retirement'
    require_exact_fixed_receipt \
        'CONNECTION_WORKERS_NATIVE=pass boundary=graceful-process-exit final_remote=joined wakelock=joined cursor=retired late_sessions=refused types=all-five producer=resource-factory network_auth=false os_inhibitor=false' \
        'native connection workers at graceful process exit'
    require_exact_fixed_receipt \
        'CONNECTION_WORKERS_EMPTY_NATIVE=pass boundary=graceful-process-exit owners=uninitialized named_workers=absent cursor=unstarted late_sessions=refused types=all-five producer=resource-factory network_auth=false os_inhibitor=false' \
        'unused native connection workers at graceful process exit'
    require_exact_fixed_receipt \
        'CONNECTION_WORKERS_FAILED_START_NATIVE=pass boundary=graceful-process-exit cleanup=failed-start wakelock=uninitialized named_workers=absent cursor=unstarted late_sessions=refused types=all-five producer=resource-factory network_auth=false os_inhibitor=false' \
        'native failed cleanup-worker start at graceful process exit'
    require_exact_fixed_receipt \
        'CONNECTION_START_FAILURE_OBSERVED kernel=EAGAIN admission=refused reservation=retired reuse=reserved retry=refused limit=restored recovery=joined' \
        'native startup refusal, reservation retirement and kernel-limit restoration'
    require_exact_fixed_receipt \
        'CONNECTION_WAKELOCK_FAILED_START_NATIVE=pass boundary=graceful-process-exit publication=refused wakelock=failed-start final_remote=uninitialized named_workers=absent cursor=unstarted late_sessions=refused types=all-five producer=resource-factory network_auth=false os_inhibitor=false' \
        'native failed wake-worker publication at graceful process exit'
    require_exact_fixed_receipt \
        'WAKELOCK_START_FAILURE_OBSERVED kernel=EAGAIN publication_refused=true retry_refused=true owner=retired reuse=reserved limit=restored recovery=joined' \
        'native wake-worker publication refusal and kernel-limit restoration'
    require_exact_fixed_receipt 'INPUT_LIFETIME_X11=pass server=owned network=none endpoint=absent cleanup=joined' \
        'native input-lifetime X11 retirement'
    require_exact_fixed_receipt \
        "INPUT_LIFETIME_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=3 process_exit_cases=4 target=linux-x86_64 scope=production-input-worker-global-text-lifetime rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'native input-lifetime guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'native input-lifetime completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = input-revocation ]; then
    mapfile -t input_release_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'INPUT_REVOCATION_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=9 unchanged=before-after$'
    )
    [ "${#input_release_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'INPUT_REVOCATION_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'native input-revocation artifact receipt differs'
    input_release_before=${input_release_artifacts[0]/INPUT_REVOCATION_ARTIFACT=pass /INPUT_REVOCATION_ARTIFACT_BEFORE=}
    input_release_before=${input_release_before% tests=9 unchanged=before-after}
    require_exact_fixed_receipt "$input_release_before" 'input-revocation artifact before execution'
    require_exact_fixed_receipt \
        'INPUT_REVOCATION_NATIVE=pass workers=2 shared_modifier=preserved foreign_key=preserved disable=before-return duplicate=inert reenable=same-worker cleanup=joined network_auth=false' \
        'native key release without ordinary keyboard planning'
    require_exact_fixed_receipt 'INPUT_REVOCATION_X11=pass server=owned network=none endpoint=absent cleanup=joined' \
        'native input X11 retirement'
    require_exact_fixed_receipt \
        "INPUT_REVOCATION_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=9 target=linux-x86_64 scope=production-peer-keyboard-revocation rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'native input-revocation guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'native input-revocation completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = input-release ]; then
    mapfile -t input_release_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'INPUT_RELEASE_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=6 unchanged=before-after$'
    )
    [ "${#input_release_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'INPUT_RELEASE_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'native input-release artifact receipt differs'
    input_release_before=${input_release_artifacts[0]/INPUT_RELEASE_ARTIFACT=pass /INPUT_RELEASE_ARTIFACT_BEFORE=}
    input_release_before=${input_release_before% tests=6 unchanged=before-after}
    require_exact_fixed_receipt "$input_release_before" 'input-release artifact before execution'
    require_exact_fixed_receipt \
        'INPUT_RELEASE_NATIVE=pass cases=16 shared_owners=2 prior_owner_retirement=no-events final_owner_release=exact-key foreign_key=preserved keyboard_state=unavailable ordinary_admission=refused registry=retired descriptors=retired whole_app=false' \
        'native key release without ordinary keyboard planning'
    require_exact_fixed_receipt 'INPUT_RELEASE_X11=pass server=owned network=none endpoint=absent cleanup=joined' \
        'native input X11 retirement'
    require_exact_fixed_receipt \
        "INPUT_RELEASE_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=6 target=linux-x86_64 scope=production-key-lease-teardown rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'native input-release guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'native input-release completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = whiteboard-helper-lifetime ]; then
    mapfile -t whiteboard_helper_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'WHITEBOARD_HELPER_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/whiteboard-helper-probe cases=8 unchanged=before-after$'
    )
    [ "${#whiteboard_helper_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'WHITEBOARD_HELPER_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'native helper artifact receipt is absent, malformed or duplicated'
    whiteboard_helper_before=${whiteboard_helper_artifacts[0]/WHITEBOARD_HELPER_ARTIFACT=pass /WHITEBOARD_HELPER_ARTIFACT_BEFORE=}
    whiteboard_helper_before=${whiteboard_helper_before% cases=8 unchanged=before-after}
    require_exact_fixed_receipt "$whiteboard_helper_before" 'native helper artifact before execution'
    require_exact_fixed_receipt \
        'WHITEBOARD_HELPER_NATIVE=pass cases=8 cli=core-main parent=kernel-admitted wrong_parent=preproof-eof listener=retired-before-proof helper=normal-exit worker=absent-before-exit window=badwindow-before-exit reconnect=refused address=rebindable overlay=two-owner-clear window_close=authenticated-cancel creator_thread=joined-live parent_exit=preproof-retired client_phase=retained-before-exit xvfb=joined' \
        'native helper process/window/endpoint cleanup receipt'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_PHASE=pass generation=retained-before-helper-exit producer=global-registration pixels=two-owner-clear cleanup=production-reap task=joined' \
        'native global client generation retained while its helper remains alive'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_REPLACEMENT=pass old=retained-through-demand successor=after-normal-reap generations=2 duplicate=shared pixels=both-generations cleanup=production-reap task=joined' \
        'native global client demanded successor after production helper reap'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_WITHDRAWAL=pass old=retained-through-withdrawal idle_observation_ms=500 successor=later-explicit-demand generations=2 pixels=both-generations cleanup=production-reap task=joined' \
        'native global client withdrawn demand and later explicit retry'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_HELPER_CLOSE=pass failure=native-window-close demand=retained old=joined-before-process-exit idle_observation_ms=500 retry=later-explicit-registration generations=2 pixels=both-generations cleanup=production-reap' \
        'native global client helper close and retained-demand refusal of automatic retry'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_ROOT_SHUTDOWN=pass admission=closed-during-and-after-drain old=retained-before-helper-exit root=joined-after-production-reap idle_observation_ms=500 generations=1 pixels=two-owner cleanup=production-reap' \
        'native global client root shutdown closes admission and joins production retirement'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_PARENT_LOSS=pass parent=pidfd-sigkill precondition=running-two-owner-pixels helper=alive-at-cli-return worker=joined window=badwindow endpoint=refused-rebindable child=normal-exit-subreaper-reaped generations=1' \
        'native global client abrupt parent loss and normal adopted helper retirement'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_HELPER_LOSS=pass helper=pidfd-sigkill parent=alive old=production-reaped task=joined window=badwindow endpoint=refused-rebindable idle_observation_ms=500 demand=retained retry=later-explicit-same-id generations=2 pixels=both-generations' \
        'native global client abrupt helper loss, production reap and explicit same-ID retry'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_LAUNCH_OWNER_LOSS=pass boundary=created-before-handoff controller=dropped process-root=controlled-server-retained parent=alive launch=joined helper=exited-reaped window=badwindow endpoint=refused-rebindable replacement=refused' \
        'native global client owner loss retires the real late-created helper before parent exit'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_OWNER_LOSS=pass boundary=running-published-helper controller=dropped process-root=controlled-server-retained parent=alive task=joined helper=terminated-reaped window=badwindow endpoint=refused-rebindable replacement=refused' \
        'native global client owner loss joins and reaps its published helper with parent retained'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_IPC_PANIC=pass boundary=native-worker-unwind parent=alive worker=absent thread=joined outcome=failed task=joined helper=terminated-reaped window=badwindow endpoint=refused-rebindable replacement=refused' \
        'native IPC worker unwind retains exact whiteboard retirement with its parent alive'
    require_exact_fixed_receipt \
        'WHITEBOARD_CLIENT_PROCESS_ROOT=pass owner=controlled-server ready=10 joined=8 panicked-joined=1 parent-loss=kernel-exit helper-retirement=before-parent-exit' \
        'native desktop IPC resource ownership through controller loss and exact thread join'
    require_exact_fixed_receipt \
        'WHITEBOARD_HELPER_CREATOR=pass thread=joined owner=alive helper=live proof=mutual pixels=two-owner-clear' \
        'native creator-thread retirement with a live parent and authenticated rendering'
    require_exact_fixed_receipt \
        'WHITEBOARD_HELPER_PARENT=pass owner=normal-exit helper=alive-at-cli-return worker=joined child=adopted-reaped' \
        'native actual-parent exit and observed helper retirement'
    require_exact_fixed_receipt \
        "WHITEBOARD_HELPER_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE cases=8 target=linux-x86_64 scope=production-whiteboard-core-cli-authenticated-overlay-and-finality rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'native helper source-bound execution receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'native helper cloud-init completion marker'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = whiteboard-display-lifetime ]; then
    mapfile -t whiteboard_display_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'WHITEBOARD_DISPLAY_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=6 unchanged=before-between-after$'
    )
    [ "${#whiteboard_display_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'WHITEBOARD_DISPLAY_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'native whiteboard artifact receipt is absent, malformed or duplicated'
    whiteboard_display_before=${whiteboard_display_artifacts[0]/WHITEBOARD_DISPLAY_ARTIFACT=pass /WHITEBOARD_DISPLAY_ARTIFACT_BEFORE=}
    whiteboard_display_before=${whiteboard_display_before% tests=6 unchanged=before-between-after}
    require_exact_fixed_receipt "$whiteboard_display_before" 'native whiteboard artifact before execution'
    require_exact_fixed_receipt \
        'WHITEBOARD_DISPLAY_NATIVE=pass backend=x11 pixels=server-readback owners=2 clear=exact-owner startup=missing-launch worker=joined terminal=before-and-after-proxy-once event_loop=retired window=destroyed-before-return state_tests=3 native_tests=2 xvfb=joined' \
        'native whiteboard pixels and cleanup receipt'
    mapfile -t whiteboard_listener_receipts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'WHITEBOARD_LISTENER_CANCEL=pass transport=unix-abstract readiness=kernel-connect unauthorized=preproof-eof worker=joined reconnect=refused address=rebindable filesystem=absent generations=32 fd_delta=0$'
    )
    [ "${#whiteboard_listener_receipts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'WHITEBOARD_LISTENER_CANCEL=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'native whiteboard listener cancellation receipt is absent, malformed or duplicated'
    require_exact_fixed_receipt "${whiteboard_listener_receipts[0]}" \
        'native whiteboard kernel listener cancellation and path observation'
    require_exact_fixed_receipt \
        "WHITEBOARD_DISPLAY_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=6 target=linux-x86_64 scope=production-whiteboard-lifecycle-listener-and-x11-pixels rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'native whiteboard display ownership receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' \
        'native whiteboard cloud-init completion marker'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = linux-password-admission ]; then
    mapfile -t linux_admission_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'LINUX_PASSWORD_ADMISSION_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=28 groups=5 unchanged=before-between-after$'
    )
    [ "${#linux_admission_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'LINUX_PASSWORD_ADMISSION_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'Linux password admission artifact receipt differs'
    linux_admission_before=${linux_admission_artifacts[0]/LINUX_PASSWORD_ADMISSION_ARTIFACT=pass /LINUX_PASSWORD_ADMISSION_ARTIFACT_BEFORE=}
    linux_admission_before=${linux_admission_before% tests=28 groups=5 unchanged=before-between-after}
    require_exact_fixed_receipt "$linux_admission_before" 'Linux password admission artifact before execution'
    require_exact_fixed_receipt \
        "LINUX_PASSWORD_ADMISSION_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=28 target=linux-x86_64 scope=production-linux-password-coordinator-and-raw-transport installed=unexecuted rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused Linux password admission receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Linux password admission completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = whiteboard-client ]; then
    mapfile -t whiteboard_client_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'WHITEBOARD_CLIENT_STATE_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=9 unchanged=before-after$'
    )
    [ "${#whiteboard_client_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'WHITEBOARD_CLIENT_STATE_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'whiteboard client state artifact receipt is absent, malformed or duplicated'
    whiteboard_client_before=${whiteboard_client_artifacts[0]/WHITEBOARD_CLIENT_STATE_ARTIFACT=pass /WHITEBOARD_CLIENT_STATE_ARTIFACT_BEFORE=}
    whiteboard_client_before=${whiteboard_client_before% tests=9 unchanged=before-after}
    require_exact_fixed_receipt "$whiteboard_client_before" 'whiteboard client state artifact before execution'
    require_exact_fixed_receipt \
        "WHITEBOARD_CLIENT_STATE_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=9 target=linux-x86_64 scope=production-whiteboard-client-state-and-command-admission rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused whiteboard client state receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused whiteboard client state cloud-init completion marker'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = whiteboard-presentation ]; then
    mapfile -t whiteboard_state_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'WHITEBOARD_PRESENTATION_STATE_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=2 unchanged=before-after$'
    )
    [ "${#whiteboard_state_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'WHITEBOARD_PRESENTATION_STATE_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'whiteboard state artifact receipt is absent, malformed or duplicated'
    whiteboard_state_before=${whiteboard_state_artifacts[0]/WHITEBOARD_PRESENTATION_STATE_ARTIFACT=pass /WHITEBOARD_PRESENTATION_STATE_ARTIFACT_BEFORE=}
    whiteboard_state_before=${whiteboard_state_before% tests=2 unchanged=before-after}
    require_exact_fixed_receipt "$whiteboard_state_before" 'whiteboard state artifact before execution'
    require_exact_fixed_receipt \
        "WHITEBOARD_PRESENTATION_STATE_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=2 target=linux-x86_64 scope=production-whiteboard-presentation-state rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused whiteboard presentation state receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused whiteboard presentation state cloud-init completion marker'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = cliprdr-read ]; then
    [ "$(/usr/bin/grep -Fc 'CLIPRDR_READ_ARTIFACT=pass ' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'cliprdr reader artifact comparison is absent or duplicated'
    require_exact_fixed_receipt \
        "CLIPRDR_READ_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=12 baseline_failed=7 baseline_controls=5 target=linux-x86_64 scope=portable-production-C-reader windows=unexecuted concurrency=unexecuted uid=1000 gid=1000 vm_network=none container_network=none source=readonly cleanup=joined" \
        'cliprdr reader component receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'cliprdr component cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = control-egress ]; then
    mapfile -t control_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'CONTROL_EGRESS_ARTIFACT=pass sha256=[0-9a-f]{64} tests=94 unchanged=before-after$'
    )
    [ "${#control_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'CONTROL_EGRESS_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'control-egress artifact receipt differs'
    require_exact_fixed_receipt \
        "CONTROL_EGRESS_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=94 target=linux-x86_64 scope=production-control-cm-egress-and-framing rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused control-egress receipt'
    require_exact_fixed_receipt \
        'PF_REAPER_ORDER=pass cases=10 deadline_ms=500 owners=native results=exact cleanup=joined' \
        'finished tunnel owners are joined independently'
    require_exact_fixed_receipt \
        'PF_REAPER_NATIVE=pass listeners=2 supervisor=independent deadline_ms=500 one_off=preserved cleanup=joined ports=rebindable' \
        'live one-off listener does not delay supervisor shutdown'
    require_exact_fixed_receipt \
        'PF_REAPER_REUSE=pass later_owners=64 pending_waiter=dropped retained_until_exit=true result=reclaimed' \
        'dropped tunnel waiters preserve bounded independent reaping'
    require_exact_fixed_receipt \
        'PF_REAPER_CAPACITY=pass accepted=32 overflow=33 action=SIGABRT child_cleanup=waited core=disabled' \
        'tunnel reaper retains at most 32 queued or pending owners'
    require_exact_fixed_receipt \
        'CONTROLLED_TUNNEL_STOP=pass cases=5 blocked=native control=production deadline_ms=500 cleanup=joined peer=double' \
        'controlled tunnel close interrupts native socket backpressure'
    require_exact_fixed_receipt \
        'CONTROLLED_TUNNEL_CONTINUE=pass pending_bytes=1048576 exact=true nonterminal=consumed directions=2 subsequent=usable cleanup=joined peer=double' \
        'nonterminal tunnel controls retain the pending write'
    require_exact_fixed_receipt \
        'CONTROLLED_TUNNEL_DUPLEX=pass roles=2 pending_bytes=1048576 reverse_bytes=8192 deadline_ms=500 inbound=one-pending-write cleanup=joined peer=double' \
        'both tunnel roles retain reverse progress during local write backpressure'
    require_exact_fixed_receipt \
        'CONTROLLED_TUNNEL_EOF=pass roles=2 pending_bytes=1048576 read_eof=native admitted_write=completed cleanup=joined peer=double' \
        'local read EOF preserves the admitted tunnel write'
    require_exact_fixed_receipt \
        'CURSOR_ECHO_CLOCK=pass cases=2 wall_fault_ms=600000 window_ms=300 elapsed=native source=production-sender' \
        'cursor echo suppression uses native elapsed time'
    require_exact_fixed_receipt \
        'CM_VOICE_CALL_ACTION=pass cases=108 identity=exact phase=exact invalid=refused queues=real' \
        'CM voice commands retain exact call and phase'
    require_exact_fixed_receipt \
        'CM_VOICE_CALL_EVENT=pass cases=108 incoming=fresh started=matching-pending closed=matching replay=refused state=preserved' \
        'CM voice events retain exact call state and monotonic admission'
    require_exact_fixed_receipt \
        'CONTROLLED_VOICE_CALL_COMMAND=pass cases=108 identity=exact phase=exact retired=quiet current=usable effects=doubles' \
        'controlled CM voice commands cannot select another call'
    require_exact_fixed_receipt \
        'CONTROLLED_VOICE_CALL_IDS=pass types=2 repeated_peer_ids=6 last_positive=usable exhaustion=refused negative=refused namespace=connection-owned' \
        'controlled voice IDs are locally owned and checked'
    require_exact_fixed_receipt \
        'CONTROLLED_VOICE_CONTROLS=pass positive=6 type_refusals=16 overlap=8 exact_id=preserved queues=real' \
        'controlled voice valid, session-type and overlap controls'
    require_exact_fixed_receipt \
        'CONTROLLED_VOICE_INVALID=pass cases=12 nonpositive=refused pending=absent notice=absent clock=irrelevant' \
        'controlled voice refuses nonpositive request IDs'
    require_exact_fixed_receipt \
        'CONTROLLED_VOICE_CLOCK=pass cases=6 positive=exact zero_clock=usable notice=once' \
        'controlled voice preserves positive IDs independently of wall time'
    require_exact_fixed_receipt \
        'CONTROLLED_VOICE_HANDOFF=pass cases=2 closed=refused timeout=refused pending=retired latch=preserved queues=real deadline=production' \
        'controlled voice rolls pending admission back after failed CM notification'
    require_exact_fixed_receipt \
        'VIEWER_VOICE_REQUEST_IDS=pass clocks=5 threads=4 requests=64 namespace=process-wide workers=joined' \
        'voice request IDs survive clock changes and concurrent callers'
    require_exact_fixed_receipt \
        'VIEWER_VOICE_REQUEST_ALLOC=pass cases=4 exhaustion=refused negative=refused last_positive=usable' \
        'voice request IDs refuse exhaustion without wrapping'
    require_exact_fixed_receipt \
        'VIEWER_VOICE_REQUEST_OWNER=pass cases=4 idle=usable repeated=quiet pending=preserved active=preserved' \
        'new voice requests preserve pending and active owners'
    require_exact_fixed_receipt \
        'VIEWER_VOICE_REQUEST_RETRY=pass cases=4 clock=frozen retired=ignored current=usable' \
        'cancelled voice replies cannot complete the next request'
    require_exact_fixed_receipt \
        'VIEWER_VOICE_REQUEST_SEND=pass attempts=1 pending=retired waiting=absent round=failed fresh=usable' \
        'failed voice sends retire pending authority and close the round'
    require_exact_fixed_receipt \
        'VIEWER_VOICE_CONTROLS=pass cases=4 duplicate_replies=8 matching=once audio_failure=closed replacement=stopped constructors=production' \
        'viewer voice matching, duplicate and device-failure controls'
    require_exact_fixed_receipt \
        'VIEWER_VOICE_MISMATCH=pass cases=24 stale=ignored pending=preserved matching=usable' \
        'viewer voice mismatches preserve current request authority'
    require_exact_fixed_receipt \
        'VIEWER_VOICE_MANUAL=pass cases=2 pending=retired late_reply=ignored peer_close=once' \
        'viewer manual voice close retires pending authority'
    require_exact_fixed_receipt \
        'VIEWER_VOICE_REMOTE=pass cases=8 pending=retired active=stopped empty=quiet late_reply=ignored' \
        'viewer remote voice close retires pending authority'
    require_exact_fixed_receipt \
        'CM_VOICE_CONTROLS=pass actions=3 conn_types=2 messages=6 siblings=preserved registry=production ffi=production queues=real' \
        'CM voice current-owner controls'
    require_exact_fixed_receipt \
        'CM_VOICE_OWNER=pass actions=3 cases=42 invalid=refused pending=refused stale=refused disconnected=refused type=confined queue=truthful fresh=usable' \
        'CM voice exact-owner and admission outcomes'
    require_exact_fixed_receipt \
        'CM_VOICE_DELAYED=pass actions=3 replacement=observed stale=refused successor=preserved fresh=usable workers=joined' \
        'delayed CM voice commands preserve replacement owners'
    require_exact_fixed_receipt \
        'CM_CHAT_CONTROLS=pass conn_types=5 payloads=10 registry=production bridge=production queue=production' \
        'CM chat current-owner payload and session-type controls'
    require_exact_fixed_receipt \
        'CM_CHAT_OWNER=pass cases=6 invalid=refused pending=refused disconnected=refused reused_id=exact fresh=usable' \
        'CM chat exact registry owner refusal and fresh recovery'
    require_exact_fixed_receipt \
        'CM_CHAT_DELAYED=pass ready=observed registry=replaced queues=exact worker=joined' \
        'delayed CM chat cannot select a replacement generation'
    require_exact_fixed_receipt \
        'CM_DISCONNECT_CONTROLS=pass conn_types=5 closes=5 history_removals=5 active_history=preserved siblings=preserved' \
        'current CM disconnect and disconnected-history controls'
    require_exact_fixed_receipt \
        'CM_DISCONNECT_OWNER=pass cases=8 invalid=refused pending=refused disconnected=refused reused_id=refused fresh=usable' \
        'CM disconnect exact owner selection'
    require_exact_fixed_receipt \
        'CM_HISTORY_OWNER=pass cases=7 invalid=refused pending=refused reused_id=refused active=preserved fresh=removed' \
        'CM disconnected-history exact owner mutation'
    require_exact_fixed_receipt \
        'CM_DISCONNECT_DELAYED=pass commands=2 registry=replaced successor=preserved fresh=usable workers=joined' \
        'delayed CM disconnect and history commands preserve successors'
    require_exact_fixed_receipt \
        'CM_CLOSE_RESULT=pass cases=8 current=accepted stale=refused pending=refused gone=refused saturation=refused' \
        'CM close reports actual queue admission'
    require_exact_fixed_receipt \
        'CM_HISTORY_RESULT=pass cases=6 current=removed stale=refused pending=refused active=refused repeat=refused' \
        'CM history reports actual registry removal'
    require_exact_fixed_receipt \
        'CURSOR_ECHO_WRITERS=pass paths=3 owner=exact position=preserved default=none movement=unchanged snapshots=exact' \
        'cursor echo input writers and sender controls'
    require_exact_fixed_receipt \
        'RECENT_DOCUMENT_MARKER=pass cases=8 source=production-file-operation existing=preserved failures=refused scope=linux-filesystem-only shell=unexecuted cleanup=joined' \
        'recent-document marker preservation and creation refusal'
    require_exact_fixed_receipt \
        'CM_BATCH_ALLOC=pass refusals=3 retries=exact queue_identity=preserved probe=SIGABRT children=joined' \
        'directory batch allocation recovery'
    require_exact_fixed_receipt \
        'CM_BATCH_CONTROL=pass counts=4 fields=exact invalid_positions=3 json=exact queue_identity=preserved' \
        'directory batch conversion and response identity'
    require_exact_fixed_receipt \
        'CM_SIZE_ALLOC=pass cases=4 copy_allocations=0 wire=exact owner=preserved probe=SIGABRT children=joined' \
        'directory size guard avoids encoded-copy allocation'
    require_exact_fixed_receipt \
        'CM_SIZE_CONTROL=pass boundaries=5 nested_entries=5 fields=exact wire=exact owner=preserved' \
        'directory size guard preserves wire bytes and limit'
    require_exact_fixed_receipt \
        'CM_PROTO_ALLOC=pass cases=9 errors=reported retries=exact wire=exact probe=SIGABRT children=joined' \
        'connection directory conversion allocation recovery'
    require_exact_fixed_receipt \
        'CM_PROTO_CONTROL=pass directories=10 batches=5 empty_single=accepted refusals=18 fields=exact wire=exact count_boundary=preserved validators=production builtin=empty' \
        'complete connection directory conversion and validation'
    require_exact_fixed_receipt \
        'CONTROL_QUEUE_ALLOC=pass refusals=3 healthy=5 probe=SIGABRT children=joined' \
        'control queue storage refusal and healthy controls'
    require_exact_fixed_receipt \
        'CM_QUEUE_ALLOC=pass refusals=7 healthy=4 probe=SIGABRT children=joined' \
        'CM result queue storage refusal and healthy controls'
    require_exact_fixed_receipt \
        'CM_RAW_BACKING=pass cases=5 original_allocation=retired-at-admission payload=exact' \
        'CM raw payload retires its original shared buffer at admission'
    require_exact_fixed_receipt \
        'CM_QUEUE_CONCURRENT=pass case=fifo producers=8 messages=128 raw_source=retired payload=exact threads=joined' \
        'concurrent CM queue source ownership and per-producer FIFO'
    require_exact_fixed_receipt \
        'CM_QUEUE_CONCURRENT=pass case=saturation producers=8 admitted=8 refused=8 terminal=once stale=refused fresh=usable threads=joined' \
        'concurrent CM saturation has one terminal outcome and exact retirement'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'control-egress cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = android-key-modifiers ]; then
    [ "$(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Ec 'ANDROID_KEY_MODIFIERS_ARTIFACT=pass sha256=[0-9a-f]{64} tests=8 unchanged=before-after$')" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'ANDROID_KEY_MODIFIERS_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'Android key modifier artifact receipt differs'
    require_exact_fixed_receipt \
        "ANDROID_KEY_MODIFIERS_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=8 target=linux-x86_64 scope=production-android-modifier-rewrite android=unexecuted rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused Android key modifier receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Android key modifier cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = file-block ]; then
    mapfile -t block_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'FILE_BLOCK_ARTIFACT=pass sha256=[0-9a-f]{64} tests=16 unchanged=before-after$'
    )
    [ "${#block_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'FILE_BLOCK_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'file-block artifact receipt differs'
    require_exact_fixed_receipt \
        'FILE_COMPRESSION_ALLOCATION=pass cases=3 refusals=3 retries=exact wire=unchanged' \
        'compression output allocation refusal and same-context retry'
    require_exact_fixed_receipt \
        'FILE_COMPRESSION_STORAGE=pass cases=5 capacity=wire wire=unchanged decode=exact' \
        'compressed output owns only its exact wire payload'
    require_exact_fixed_receipt \
        'FILE_COMPRESSION_PACKING=pass cases=3 refusals=3 retries=exact capacity=wire children=joined' \
        'compressed output packing refusal and exact retry'
    require_exact_fixed_receipt \
        'DECOMPRESSION_INPUT=pass paths=2 sizes=3 healthy=6 refused=6 probe=SIGABRT children=joined' \
        'slice decoder existing input storage'
    require_exact_fixed_receipt \
        'SHARED_DECODE_ALLOC=pass paths=2 refusal_points=4 refusals=8 controls=10 probe=SIGABRT children=joined' \
        'shared decoder output allocation refusal and exact retry'
    require_exact_fixed_receipt \
        "FILE_BLOCK_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=16 target=linux-x86_64 scope=production-file-block-decoder-and-compressor rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused file-block receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'file-block cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = fusermount-process ]; then
    mapfile -t process_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'FUSE_PROCESS_ARTIFACT=pass sha256=[0-9a-f]{64} tests=18 unchanged=before-after$'
    )
    [ "${#process_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'FUSE_PROCESS_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'FUSE process artifact receipt differs'
    require_exact_fixed_receipt \
        "FUSE_PROCESS_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=44 target=linux-x86_64 scope=production-helper-and-root-dispatch rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused FUSE process receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'FUSE process cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = fusermount-fd ]; then
    mapfile -t fd_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'FUSE_FD_ARTIFACT=pass sha256=[0-9a-f]{64} tests=9 unchanged=before-after$'
    )
    [ "${#fd_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'FUSE_FD_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'FUSE fd artifact receipt differs'
    require_exact_fixed_receipt \
        "FUSE_FD_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=9 target=linux-x86_64 scope=production-descriptor-transfer rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused FUSE fd receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'FUSE fd cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = audio-buffer ]; then
    mapfile -t buffer_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'AUDIO_BUFFER_ARTIFACT=pass sha256=[0-9a-f]{64} tests=28 unchanged=before-after$'
    )
    [ "${#buffer_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'AUDIO_BUFFER_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'audio-buffer artifact receipt differs'
    require_exact_fixed_receipt \
        "AUDIO_BUFFER_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=28 target=linux-x86_64 scope=production-portable-pcm-buffer rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused audio-buffer receipt'
    require_exact_fixed_receipt \
        'AUDIO_BUFFER_RESERVATION=pass cases=4 probe=panic survivor=preserved recovery=pass' \
        'audio-buffer storage refusal and recovery'
    require_exact_fixed_receipt 'AUDIO_BUFFER_GEOMETRY=pass cases=5 allocations=0 panics=0' \
        'audio-buffer invalid output geometry'
    require_exact_fixed_receipt 'AUDIO_PCM_EXPIRY=pass cases=4 deadline_ms=1000 fresh=preserved partial=expired contention=nonblocking recovery=exact' \
        'audio-buffer expiry and fresh recovery'
    require_exact_fixed_receipt 'AUDIO_PCM_METADATA=pass probe=refused reservation=fallible recovery=exact' \
        'audio-buffer age metadata reservation'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'audio-buffer cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = audio-mailbox ]; then
    mapfile -t audio_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'AUDIO_MAILBOX_ARTIFACT=pass sha256=[0-9a-f]{64} tests=53 unchanged=before-after$'
    )
    [ "${#audio_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'AUDIO_MAILBOX_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'audio-mailbox artifact receipt differs'
    require_exact_fixed_receipt \
        "AUDIO_MAILBOX_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=53 target=linux-x86_64 scope=production-mailbox-and-generated-protobuf rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused audio-mailbox receipt'
    require_exact_fixed_receipt \
        'AUDIO_MAILBOX_ALLOC=pass refusals=10 healthy=6 probe=SIGABRT children=joined' \
        'audio admission allocation refusal and healthy packet preservation'
    require_exact_fixed_receipt \
        'AUDIO_DECODE_STORAGE=pass refusals=10 healthy=10 decode_failure=1 probe=SIGABRT children=22' \
        'native Opus decoder storage refusal and worker finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'audio-mailbox cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = resolution-restoration ]; then
    mapfile -t restoration_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'RESOLUTION_RESTORATION_ARTIFACT=pass sha256=[0-9a-f]{64} tests=6 unchanged=before-after$'
    )
    [ "${#restoration_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'RESOLUTION_RESTORATION_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'resolution-restoration artifact receipt is absent, malformed or duplicated'
    require_exact_fixed_receipt \
        "RESOLUTION_RESTORATION_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=6 target=linux-x86_64 scope=production-record-identity-with-callback-fixtures rust=1.75.0 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused resolution-restoration receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'resolution-restoration cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = file-receive-caller ]; then
    mapfile -t file_receive_parent_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'FILE_RECEIVE_PARENT_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=44 groups=7 unchanged=before-between-after execution_seconds=[0-9]+$'
    )
    [ "${#file_receive_parent_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'FILE_RECEIVE_PARENT_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'file-receive parent artifact receipt differs'
    [ "$(/usr/bin/grep -Ec 'FILE_RECEIVE_PARENT_BRIDGE=pass rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'FILE_RECEIVE_PARENT_BRIDGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'file-receive generated Rust bridge binding differs'
    require_exact_fixed_receipt \
        "ANDROID_RUST_FRB=pass flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN source=exact-pushed network=none outputs=readonly-publication" \
        'file-receive fresh bridge generation'
    require_exact_fixed_receipt \
        "FILE_RECEIVE_PARENT_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=44 target=linux-x86_64 scope=complete-parent-file-receive-callers rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'file-receive parent compilation and native caller results'
    require_exact_fixed_receipt \
        'FILE_RECEIVE_PARENT_BRIDGE_STORAGE=pass tools=retired builder_image=absent trim=guest-root-only' \
        'file-receive completed bridge phase storage retirement'
    require_exact_fixed_receipt \
        'CM_OWNER_BEFORE=pass source=c16ec444530f001145395c3d4974d2d5d57df960 function_sha256=a1973487bd83eed992b357615b7024bf4e96fe243250e668e15dd1c0f355be53 fixture_sha256=20420e74f04c3f443d6930651b6bf37a592a730c16d87caa01c5ec5a4dc3d71d' \
        'native CM owner counterexample identity'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'file-receive parent cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = cm-duration ]; then
    mapfile -t cm_duration_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'CM_DURATION_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=2 groups=1 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#cm_duration_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'CM_DURATION_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'CM duration artifact receipt differs'
    require_exact_fixed_receipt \
        "CM_DURATION_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=2 target=linux-x86_64 scope=production-cm-clock-and-two-process-ipc installed=unexecuted rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'CM duration parent compilation and native component result'
    [ "$(/usr/bin/grep -Ec 'CM_DURATION_BRIDGE=pass rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'CM_DURATION_BRIDGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'CM duration generated bridge binding differs'
    require_exact_fixed_receipt \
        "ANDROID_RUST_FRB=pass flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN source=exact-pushed network=none outputs=readonly-publication" \
        'CM duration fresh bridge generation'
    require_exact_fixed_receipt \
        'CM_DURATION_BRIDGE_STORAGE=pass tools=retired builder_image=absent trim=guest-root-only' \
        'joined bridge preparation storage retirement'
    require_exact_fixed_receipt \
        'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' \
        'fresh direct-password generated API absence'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'CM duration cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = cm-file-log ]; then
    mapfile -t cm_file_log_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'CM_FILE_LOG_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=2 groups=1 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#cm_file_log_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'CM_FILE_LOG_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'CM file log artifact receipt differs'
    require_exact_fixed_receipt \
        "CM_FILE_LOG_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=2 target=linux-x86_64 scope=production-cm-terminal-logs-and-native-unix-responses installed=unexecuted rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'CM file log parent compilation and native component result'
    [ "$(/usr/bin/grep -Ec 'CM_FILE_LOG_BRIDGE=pass rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'CM_FILE_LOG_BRIDGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'CM file log generated bridge binding differs'
    require_exact_fixed_receipt \
        "ANDROID_RUST_FRB=pass flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN source=exact-pushed network=none outputs=readonly-publication" \
        'CM file log fresh bridge generation'
    require_exact_fixed_receipt \
        'CM_FILE_LOG_BRIDGE_STORAGE=pass tools=retired builder_image=absent trim=guest-root-only' \
        'joined bridge preparation storage retirement'
    require_exact_fixed_receipt \
        'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' \
        'fresh direct-password generated API absence'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'CM file log cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = idle-timeout ]; then
    mapfile -t idle_timeout_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'IDLE_TIMEOUT_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=1 groups=1 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#idle_timeout_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'IDLE_TIMEOUT_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'Idle timeout artifact receipt differs'
    require_exact_fixed_receipt \
        "IDLE_TIMEOUT_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=1 target=linux-x86_64 scope=production-config-and-idle-timer-admission installed=unexecuted rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'Idle timeout parent compilation and native component result'
    [ "$(/usr/bin/grep -Ec 'IDLE_TIMEOUT_BRIDGE=pass rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'IDLE_TIMEOUT_BRIDGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'Idle timeout generated bridge binding differs'
    require_exact_fixed_receipt \
        "ANDROID_RUST_FRB=pass flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN source=exact-pushed network=none outputs=readonly-publication" \
        'Idle timeout fresh bridge generation'
    require_exact_fixed_receipt \
        'IDLE_TIMEOUT_BRIDGE_STORAGE=pass tools=retired builder_image=absent trim=guest-root-only' \
        'joined bridge preparation storage retirement'
    require_exact_fixed_receipt \
        'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' \
        'fresh direct-password generated API absence'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Idle timeout cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = cm-read-tick ]; then
    mapfile -t cm_read_tick_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'CM_READ_TICK_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=2 groups=2 unchanged=before-between-after execution_seconds=[0-9]+$'
    )
    [ "${#cm_read_tick_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'CM_READ_TICK_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'CM read tick artifact receipt differs'
    require_exact_fixed_receipt \
        "CM_READ_TICK_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=2 target=linux-x86_64 scope=production-cm-single-job-read-tick-and-native-unix-responses installed=unexecuted rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'CM read tick parent compilation and native component result'
    [ "$(/usr/bin/grep -Ec 'CM_READ_TICK_BRIDGE=pass rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'CM_READ_TICK_BRIDGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'CM read tick generated bridge binding differs'
    require_exact_fixed_receipt \
        "ANDROID_RUST_FRB=pass flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN source=exact-pushed network=none outputs=readonly-publication" \
        'CM read tick fresh bridge generation'
    require_exact_fixed_receipt \
        'CM_READ_TICK_BRIDGE_STORAGE=pass tools=retired builder_image=absent trim=guest-root-only' \
        'joined bridge preparation storage retirement'
    require_exact_fixed_receipt \
        'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' \
        'fresh direct-password generated API absence'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'CM read tick cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = android-client-drain ]; then
    mapfile -t android_client_drain_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'ANDROID_CLIENT_DRAIN_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=55 groups=4 unchanged=before-between-after execution_seconds=[0-9]+$'
    )
    [ "${#android_client_drain_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'ANDROID_CLIENT_DRAIN_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'Android client drain artifact receipt differs'
    require_exact_fixed_receipt \
        "ANDROID_CLIENT_DRAIN_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=55 target=linux-x86_64 scope=production-owner-transitions-and-viewer-display-state android=unexecuted rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'Android client drain parent compilation and native component result'
    [ "$(/usr/bin/grep -Ec 'ANDROID_CLIENT_DRAIN_BRIDGE=pass rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'ANDROID_CLIENT_DRAIN_BRIDGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'Android client drain generated bridge binding differs'
    require_exact_fixed_receipt \
        "ANDROID_RUST_FRB=pass flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN source=exact-pushed network=none outputs=readonly-publication" \
        'Android client drain fresh bridge generation'
    require_exact_fixed_receipt \
        'ANDROID_CLIENT_DRAIN_BRIDGE_STORAGE=pass tools=retired builder_image=absent trim=guest-root-only' \
        'joined bridge preparation storage retirement'
    require_exact_fixed_receipt \
        'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' \
        'fresh direct-password generated API absence'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Android client drain cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = local-file-listing ]; then
    mapfile -t local_file_listing_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'LOCAL_FILE_LISTING_ARTIFACT=pass sha256=[0-9a-f]{64} library=/cargo-target/debug/liblibrustdesk.so dart_sha256=[0-9a-f]{64} tests=5 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#local_file_listing_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'LOCAL_FILE_LISTING_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'local file-listing artifact receipt differs'
    require_exact_fixed_receipt \
        "LOCAL_FILE_LISTING_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=5 target=linux-x86_64 scope=generated-dart-api-to-complete-rust-cdylib rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'local file-listing complete library and generated Dart API result'
    require_exact_fixed_receipt \
        "LOCAL_FILE_LISTING_DART_BUILD=pass compiler=flutter-$FLUTTER_PRESENTATION_CANDIDATE_VERSION format=aot-executable generated_api=exact source=exact-pushed" \
        'local file-listing generated Dart consumer compilation'
    require_exact_fixed_receipt \
        'LOCAL_FILE_LISTING_DART=pass cases=5 exports=2 native_errors=8 recovery=pass fixtures=retired' \
        'local file-listing actual Dart transport and recovery'
    for listing_case in filesystem_errors entry_budget_recovery empty_hidden_success link_navigation_and_recursion unicode_and_escaped_names; do
        require_exact_fixed_receipt "LOCAL_FILE_LISTING_DART_CASE=pass name=$listing_case" \
            'local file-listing exact Dart case'
    done
    [ "$(/usr/bin/grep -Ec 'LOCAL_FILE_LISTING_BRIDGE=pass rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'LOCAL_FILE_LISTING_BRIDGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'local file-listing generated bridge binding differs'
    require_exact_fixed_receipt \
        "ANDROID_RUST_FRB=pass flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN source=exact-pushed network=none outputs=readonly-publication" \
        'local file-listing fresh bridge generation'
    require_exact_fixed_receipt \
        'LOCAL_FILE_LISTING_BRIDGE_STORAGE=pass tools=retired builder_image=absent trim=guest-root-only' \
        'joined bridge preparation storage retirement'
    require_exact_fixed_receipt \
        'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' \
        'fresh direct-password generated API absence'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'local file-listing cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = viewer-resume ]; then
    mapfile -t viewer_resume_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'VIEWER_RESUME_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=24 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#viewer_resume_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'VIEWER_RESUME_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'viewer resume artifact receipt differs'
    require_exact_fixed_receipt \
        "VIEWER_RESUME_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=24 target=linux-x86_64 scope=production-viewer-connection-callers-and-cli-parser rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'viewer resume parent compilation and native component result'
    require_exact_fixed_receipt \
        'VIEWER_RESUME_CLI_CHECK=pass target=rustdesk features=linux-pkg-config,cli runtime=unexecuted' \
        'actual CLI binary caller compilation'
    [ "$(/usr/bin/grep -Ec 'VIEWER_RESUME_BRIDGE=pass rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'VIEWER_RESUME_BRIDGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'viewer resume generated bridge binding differs'
    require_exact_fixed_receipt \
        "ANDROID_RUST_FRB=pass flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN source=exact-pushed network=none outputs=readonly-publication" \
        'viewer resume fresh bridge generation'
    require_exact_fixed_receipt \
        'VIEWER_RESUME_BRIDGE_STORAGE=pass tools=retired builder_image=absent trim=guest-root-only' \
        'joined bridge preparation storage retirement'
    require_exact_fixed_receipt \
        'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' \
        'fresh direct-password generated API absence'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'viewer resume cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = remote-restart ]; then
    mapfile -t remote_restart_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'REMOTE_RESTART_ARTIFACT=complete sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=9 exit_code=0 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#remote_restart_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'REMOTE_RESTART_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'remote restart artifact receipt differs'
    require_exact_fixed_receipt \
        "REMOTE_RESTART_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=9 target=linux-x86_64 scope=production-viewer-restart-admission rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'remote restart parent compilation and native component result'
    [ "$(/usr/bin/grep -Ec 'REMOTE_RESTART_BRIDGE=pass rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'REMOTE_RESTART_BRIDGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'remote restart generated bridge binding differs'
    require_exact_fixed_receipt \
        "ANDROID_RUST_FRB=pass flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN source=exact-pushed network=none outputs=readonly-publication" \
        'remote restart fresh bridge generation'
    require_exact_fixed_receipt \
        'REMOTE_RESTART_BRIDGE_STORAGE=pass tools=retired builder_image=absent trim=guest-root-only' \
        'joined bridge preparation storage retirement'
    require_exact_fixed_receipt \
        'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' \
        'fresh direct-password generated API absence'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'remote restart cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = viewer-credentials ]; then
    mapfile -t viewer_credential_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'VIEWER_CREDENTIAL_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=10 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#viewer_credential_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'VIEWER_CREDENTIAL_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'viewer credential artifact receipt differs'
    require_exact_fixed_receipt \
        "VIEWER_CREDENTIAL_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=10 target=linux-x86_64 scope=production-peer-credentials-and-exported-session-factory rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'viewer credential parent compilation and native component result'
    [ "$(/usr/bin/grep -Ec 'VIEWER_CREDENTIAL_BRIDGE=pass rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'VIEWER_CREDENTIAL_BRIDGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'viewer credential generated bridge binding differs'
    require_exact_fixed_receipt \
        "ANDROID_RUST_FRB=pass flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN source=exact-pushed network=none outputs=readonly-publication" \
        'viewer credential fresh bridge generation'
    require_exact_fixed_receipt \
        'VIEWER_CREDENTIAL_BRIDGE_STORAGE=pass tools=retired builder_image=absent trim=guest-root-only' \
        'joined bridge preparation storage retirement'
    require_exact_fixed_receipt \
        'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' \
        'fresh direct-password generated API absence'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'viewer credential cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = clipboard-filetime ]; then
    [ "$(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Ec 'CLIPBOARD_FILETIME_ARTIFACT=complete sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/clipboard-[0-9a-f]{16} tests=27 exit_code=0 unchanged=before-between-after execution_seconds=[0-9]+$')" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'CLIPBOARD_FILETIME_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'clipboard timestamp artifact receipt differs'
    require_exact_fixed_receipt \
        "CLIPBOARD_FILETIME_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=27 target=linux-x86_64 scope=clipboard-library-file-descriptors rust=1.75.0 features=unix-file-copy-paste vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly cleanup=joined" \
        'clipboard timestamp native library result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'clipboard timestamp completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = recording-output ]; then
    mapfile -t recording_output_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'RECORDING_OUTPUT_ARTIFACT=complete sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/scrap-[0-9a-f]{16} tests=38 exit_code=0 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#recording_output_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'RECORDING_OUTPUT_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'recording output artifact receipt differs'
    require_exact_fixed_receipt \
        "RECORDING_OUTPUT_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=38 target=linux-x86_64 scope=scrap-library-native-webm-and-parent-check rust=1.75.0 features=linux-pkg-config vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'recording output compilation and native result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'recording output cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = viewer-video ]; then
    mapfile -t viewer_video_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'VIEWER_VIDEO_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=27 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#viewer_video_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'VIEWER_VIDEO_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'viewer video artifact receipt differs'
    require_exact_fixed_receipt \
        "VIEWER_VIDEO_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=27 target=linux-x86_64 scope=complete-parent-library-native-decoder-and-recording-outcomes rust=1.75.0 features=linux-pkg-config vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'viewer video compilation and native result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'viewer video cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "${#NAMED_TEST_ARGUMENTS[@]}" -ne 0 ]; then
    named_test_receipt="NAMED_TESTS_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE groups=${#NAMED_TEST_GROUPS[@]}"
    named_test_scope="target=linux-x86_64 rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly cleanup=joined"
    mapfile -t named_test_receipts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE "$named_test_receipt passed=[1-9][0-9]* ignored=[0-9]+ $named_test_scope\$"
    )
    mapfile -t named_test_results < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE '(NAMED_TEST=(ok|ignored) target=[A-Za-z0-9_:-]+ name=[A-Za-z0-9_:]+|NAMED_TESTS_FILTER target=.*|NAMED_TESTS_GROUP=pass .*)$'
    )
    named_test_groups="$(printf '%s\n' "${named_test_results[@]}" | /usr/bin/sed -nE 's/^NAMED_TESTS_GROUP=pass (.*) passed=[1-9][0-9]* ignored=[0-9]+$/\1/p')"
    [ "$named_test_groups" = "$(printf '%s\n' "${NAMED_TEST_GROUPS[@]}")" ] \
        && [ "${#named_test_receipts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'NAMED_TESTS_VM=' "$SERIAL_LOG")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'NAMED_TEST=FAILED ' "$SERIAL_LOG")" -eq 0 ] \
        && [ "${named_test_receipts[0]}" = "$named_test_receipt passed=$(printf '%s\n' "${named_test_results[@]}" | /usr/bin/grep -Fc 'NAMED_TEST=ok ') ignored=$(printf '%s\n' "${named_test_results[@]}" | /usr/bin/grep -Fc 'NAMED_TEST=ignored ') $named_test_scope" ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'named-test results differ from their receipt'; }
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'named-test cloud-init completion'
    printf '%s\n' "${named_test_results[@]}" "${named_test_receipts[0]}"
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = windows-rust-check ]; then
    mapfile -t windows_check_receipts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            "WINDOWS_RUST_CHECK_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE steps=[1-9][0-9]* files=[1-9][0-9]* not_read=[0-9]+ not_compiled=[1-9][0-9]* target=x86_64-pc-windows-msvc rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly linked=no windows=unexecuted cleanup=joined\$"
    )
    [ "${#windows_check_receipts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'WINDOWS_RUST_CHECK_VM=' "$SERIAL_LOG")" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Windows Rust check receipt is absent or differs'; }
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Windows Rust check cloud-init completion'
    /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE 'WINDOWS_CHECK_(STEP=pass|NOT_COMPILED|NOT_READ) .*$'
    printf '%s\n' "${windows_check_receipts[0]}"
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = option-ack ]; then
    mapfile -t option_ack_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'OPTION_ACK_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=2 unchanged=before-after execution_seconds=[0-9]+$'
    )
    require_exact_fixed_receipt \
        'OPTION_ACK_FRAMED=observed cases=10 rejected=10 preserved=10 peer=unix transaction=production' \
        'framed main IPC refusals and preserved settings'
    [ "$(/usr/bin/grep -Fc 'OPTION_ACK_FRAME_CASE=' "$SERIAL_LOG")" -eq 10 ] \
        || fail 'framed main IPC case inventory differs'
    [ "${#option_ack_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'OPTION_ACK_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'option acknowledgement artifact receipt differs'
    mapfile -t option_wire_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'OPTION_WIRE_ARTIFACT=pass sha256=[0-9a-f]{64} library=/cargo-target/debug/liblibrustdesk.so dart_sha256=[0-9a-f]{64} cases=90 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "$(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Ec 'FLUTTER_KEYBOARD_ARTIFACT=observed sha256=[0-9a-f]{64} tests=12 exit_code=0$')" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'FLUTTER_KEYBOARD_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'Flutter keyboard native artifact receipt differs'
    [ "${#option_wire_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'OPTION_WIRE_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'option bridge artifact receipt differs'
    require_exact_fixed_receipt \
        "OPTION_WIRE_DART_BUILD=pass compiler=flutter-$FLUTTER_PRESENTATION_CANDIDATE_VERSION format=aot-executable generated_api=exact source=exact-pushed" \
        'option bridge Dart client compilation'
    require_exact_fixed_receipt \
        'OPTION_WIRE_DART=pass cases=4 native_errors=11 error=RESULT_ERROR cache=preserved config=preserved reads=sync-and-async' \
        'option bridge native errors and unchanged state'
    for case_name in invalid_key oversized_value missing_receiver repeated_failure_and_readback; do
        require_exact_fixed_receipt "OPTION_WIRE_DART_CASE=pass name=$case_name" \
            "option bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'OPTION_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 4 ] \
        || fail 'option bridge named case inventory differs'
    require_exact_fixed_receipt \
        'FAVORITES_WIRE_DART=pass cases=4 native_errors=2 error=RESULT_ERROR failed_state=preserved retry=durable concurrent=preserved idempotent=without-write' \
        'favorite native bridge failures and membership outcomes'
    for case_name in initial_commit failed_add_retry failed_remove_retry concurrent_membership; do
        require_exact_fixed_receipt "FAVORITES_WIRE_DART_CASE=pass name=$case_name" \
            "favorite native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'FAVORITES_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 4 ] \
        || fail 'favorite native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'KEYBOARD_WIRE_DART=pass cases=3 native_errors=1 error=RESULT_ERROR failed_mapping=preserved failed_file=preserved retry=durable unrelated=preserved' \
        'keyboard native bridge failure and retry outcomes'
    for case_name in initial_commit failed_write_retry idempotent_without_write; do
        require_exact_fixed_receipt "KEYBOARD_WIRE_DART_CASE=pass name=$case_name" \
            "keyboard native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'KEYBOARD_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 3 ] \
        || fail 'keyboard native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'LOCAL_PREF_WIRE_DART=pass cases=5 native_errors=4 error=RESULT_ERROR failed_state=preserved retry=durable language=explicit-empty input_source=durable idempotent=without-write unrelated=preserved' \
        'local preference bridge failure and retry outcomes'
    for case_name in initial_commit failed_replace_retry failed_remove_retry system_language_and_idempotence input_source_retry_and_idempotence; do
        require_exact_fixed_receipt "LOCAL_PREF_WIRE_DART_CASE=pass name=$case_name" \
            "local preference bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'LOCAL_PREF_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 5 ] \
        || fail 'local preference bridge named case inventory differs'
    require_exact_fixed_receipt \
        'UI_STATE_WIRE_DART=pass cases=4 native_errors=2 error=RESULT_ERROR failed_state=preserved retry=durable idempotent=without-write namespaces=isolated unrelated=preserved' \
        'Flutter preference bridge failure and retry outcomes'
    for case_name in initial_commit failed_replace_retry failed_remove_retry idempotent_and_namespace_isolation; do
        require_exact_fixed_receipt "UI_STATE_WIRE_DART_CASE=pass name=$case_name" \
            "Flutter preference bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'UI_STATE_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 4 ] \
        || fail 'Flutter preference bridge named case inventory differs'
    require_exact_fixed_receipt \
        'VOICE_INPUT_EXPORT_BEFORE=observed failure_reported=false failed_read_default=true viewer_preserved=true' \
        'historical voice-call input export hides missing-receiver failure'
    require_exact_fixed_receipt \
        'VOICE_INPUT_EXPORT_NATIVE=observed failure_reported=true read_failure_reported=true viewer_selected=true viewer_preserved=true config_preserved=true' \
        'voice-call input export reports failure and preserves viewer state'
    require_exact_fixed_receipt \
        'LAST_PEER_EXPORT_NATIVE=observed history_preserved=true session_admitted=true no_peer_started=true duplicate_refused=true duplicate_history_preserved=true retry_persisted=true' \
        'last-peer persistence failure preserves session admission and permits durable retry'
    require_exact_fixed_receipt \
        'DEFAULT_PREF_WIRE_DART=pass cases=5 native_errors=3 error=RESULT_ERROR failed_state=preserved retry=durable source_failure=refused concurrent_keys=preserved effective=normalized idempotent=without-write' \
        'default preference transaction and native effective acknowledgement'
    for case_name in initial_commit failed_replace_retry failed_remove_retry concurrent_single_key unreadable_source_refusal; do
        require_exact_fixed_receipt "DEFAULT_PREF_WIRE_DART_CASE=pass name=$case_name" \
            "default preference native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'DEFAULT_PREF_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 5 ] \
        || fail 'default preference native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'PEER_PREF_EXPORT_BEFORE=observed normal_quality_return=true normal_fps_return=true' \
        'historical peer preference exports hide persistence failure'
    require_exact_fixed_receipt \
        'PEER_PREF_EXPORT_NATIVE=observed failure_reported=true cache_preserved=true volatile_fps_preserved=true file_preserved=true no_failed_command=true retry_durable=true runtime_metadata_preserved=true unreadable_refused=true bounds_refused=true missing_session_refused=true cleanup=joined' \
        'peer preferences commit before cache and command publication'
    require_exact_fixed_receipt \
        'PEER_PREF_WIRE_DART=pass cases=6 native_errors=10 error=RESULT_ERROR failed_state=preserved retry=durable source_failure=refused bounds=refused no_peer_started=true' \
        'peer preference generated native bridge outcomes'
    for case_name in durable_effective_roundtrip failed_quality_retry failed_fps_retry unreadable_source invalid_values missing_session; do
        require_exact_fixed_receipt "PEER_PREF_WIRE_DART_CASE=pass name=$case_name" \
            "peer preference native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'PEER_PREF_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 6 ] \
        || fail 'peer preference native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'TRACKPAD_EXPORT_BEFORE=observed normal_return=true cache_without_commit=true file_preserved=true' \
        'historical trackpad save publishes cache without durable commit'
    require_exact_fixed_receipt \
        'TRACKPAD_EXPORT_NATIVE=observed failure_reported=true cache_preserved=true file_preserved=true retry_durable=true unrelated_preserved=true unreadable_refused=true bounds_refused=true missing_session_refused=true no_peer_started=true cleanup=joined' \
        'trackpad native preference commits before publication'
    require_exact_fixed_receipt \
        'TRACKPAD_WIRE_DART=pass cases=5 native_errors=5 error=RESULT_ERROR failed_state=preserved retry=durable source_failure=refused bounds=refused no_peer_started=true' \
        'trackpad generated native bridge outcomes'
    for case_name in effective_bounds_roundtrip failed_write_retry unreadable_source_retry invalid_bounds missing_session; do
        require_exact_fixed_receipt "TRACKPAD_WIRE_DART_CASE=pass name=$case_name" \
            "trackpad native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'TRACKPAD_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 5 ] \
        || fail 'trackpad native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'KEYBOARD_MODE_EXPORT_BEFORE=observed normal_return=true cache_without_commit=true file_preserved=true' \
        'historical keyboard mode setter hides persistence failure'
    require_exact_fixed_receipt \
        'KEYBOARD_MODE_EXPORT_NATIVE=observed failure_reported=true cache_preserved=true file_preserved=true retry_durable=true unrelated_preserved=true unreadable_refused=true invalid_refused=true unsupported_refused=true missing_session_refused=true no_peer_started=true cleanup=joined' \
        'keyboard mode commits before cache and notification'
    require_exact_fixed_receipt \
        'KEYBOARD_MODE_WIRE_DART=pass cases=5 native_errors=5 error=RESULT_ERROR failed_state=preserved retry=durable source_failure=refused unsupported=refused no_peer_started=true' \
        'keyboard mode generated native bridge outcomes'
    for case_name in committed_roundtrip failed_write_retry unreadable_source_retry invalid_or_unsupported missing_session; do
        require_exact_fixed_receipt "KEYBOARD_MODE_WIRE_DART_CASE=pass name=$case_name" \
            "keyboard mode native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'KEYBOARD_MODE_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 5 ] \
        || fail 'keyboard mode native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'IMAGE_PRESET_EXPORT_BEFORE=observed normal_return=true cache_without_commit=true fps_without_commit=true commands_without_commit=true file_preserved=true' \
        'historical image preset publishes cache, FPS and commands after failed persistence'
    require_exact_fixed_receipt \
        'IMAGE_PRESET_EXPORT_NATIVE=observed failure_reported=true cache_preserved=true fps_preserved=true file_preserved=true no_failed_command=true retry_durable=true coherent_command=true unreadable_refused=true invalid_refused=true missing_session_refused=true unrelated_preserved=true no_peer_started=true cleanup=joined' \
        'image preset commits before cache, automatic FPS and command publication'
    require_exact_fixed_receipt \
        'IMAGE_PRESET_WIRE_DART=pass cases=5 native_errors=7 error=RESULT_ERROR failed_state=preserved retry=durable source_failure=refused custom_marker=refused no_peer_started=true' \
        'image preset generated native bridge outcomes'
    for case_name in preset_and_custom_paths failed_write_retry unreadable_source_retry invalid_values missing_session; do
        require_exact_fixed_receipt "IMAGE_PRESET_WIRE_DART_CASE=pass name=$case_name" \
            "image preset native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'IMAGE_PRESET_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 5 ] \
        || fail 'image preset native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'VIEW_STYLE_EXPORT_BEFORE=observed normal_return=true cache_without_commit=true file_preserved=true' \
        'historical view style publishes cache after failed persistence'
    require_exact_fixed_receipt \
        'VIEW_STYLE_EXPORT_NATIVE=observed failure_reported=true cache_preserved=true file_preserved=true retry_durable=true unreadable_refused=true invalid_refused=true missing_session_refused=true unrelated_preserved=true no_peer_started=true cleanup=joined' \
        'view style commits before selected cache publication'
    require_exact_fixed_receipt \
        'VIEW_STYLE_WIRE_DART=pass cases=5 native_errors=6 error=RESULT_ERROR failed_state=preserved retry=durable source_failure=refused invalid=refused no_peer_started=true' \
        'view style generated native bridge outcomes'
    for case_name in committed_roundtrip failed_write_retry unreadable_source_retry invalid_values missing_session; do
        require_exact_fixed_receipt "VIEW_STYLE_WIRE_DART_CASE=pass name=$case_name" \
            "view style native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'VIEW_STYLE_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 5 ] \
        || fail 'view style native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'SESSION_FLUTTER_EXPORT_BEFORE=observed normal_return=true scale_cache_without_commit=true canvas_cache_without_commit=true files_preserved=true' \
        'historical session Flutter cache publication after failed persistence'
    require_exact_fixed_receipt \
        'SESSION_FLUTTER_EXPORT_NATIVE=observed failure_reported=true cache_preserved=true files_preserved=true retry_durable=true unreadable_refused=true invalid_scale_refused=true invalid_canvas_refused=true invalid_read_refused=true default_percent=true empty_canvas=true missing_session_refused=true unrelated_preserved=true no_peer_started=true cleanup=joined' \
        'named session preference outcomes and atomic custom scale pair'
    require_exact_fixed_receipt \
        'CUSTOM_SCALE_WIRE_DART=pass cases=6 native_errors=10 error=RESULT_ERROR pair=durable failed_state=preserved retry=durable invalid_read=refused no_peer_started=true' \
        'custom scale generated native bridge outcomes'
    for case_name in committed_roundtrip failed_write_retry unreadable_source_retry invalid_percent missing_session invalid_stored_value; do
        require_exact_fixed_receipt "CUSTOM_SCALE_WIRE_DART_CASE=pass name=$case_name" \
            "custom scale native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'CUSTOM_SCALE_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 6 ] \
        || fail 'custom scale native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'SAVED_CANVAS_WIRE_DART=pass cases=6 native_errors=17 error=RESULT_ERROR failed_state=preserved retry=durable invalid_read=refused empty=removed no_peer_started=true' \
        'saved canvas generated native bridge outcomes'
    for case_name in committed_roundtrip failed_write_retry unreadable_source_retry invalid_values missing_session invalid_stored_value; do
        require_exact_fixed_receipt "SAVED_CANVAS_WIRE_DART_CASE=pass name=$case_name" \
            "saved canvas native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'SAVED_CANVAS_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 6 ] \
        || fail 'saved canvas native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'SCROLL_PREF_EXPORT_BEFORE=observed normal_return=true style_cache_without_commit=true thickness_cache_without_commit=true files_preserved=true' \
        'historical scrolling cache publication after failed storage'
    require_exact_fixed_receipt \
        'SCROLL_PREF_EXPORT_NATIVE=observed failure_reported=true cache_preserved=true files_preserved=true retry_durable=true unreadable_refused=true invalid_style_refused=true invalid_thickness_refused=true invalid_read_refused=true missing_session_refused=true unrelated_preserved=true no_peer_started=true cleanup=joined' \
        'scrolling selected-field persistence and refusal outcomes'
    require_exact_fixed_receipt \
        'SCROLL_STYLE_WIRE_DART=pass cases=6 native_errors=9 error=RESULT_ERROR failed_state=preserved retry=durable invalid_read=refused no_peer_started=true' \
        'scroll style generated native bridge outcomes'
    for case_name in committed_roundtrip failed_write_retry unreadable_source_retry invalid_values missing_session invalid_stored_value; do
        require_exact_fixed_receipt "SCROLL_STYLE_WIRE_DART_CASE=pass name=$case_name" \
            "scroll style native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'SCROLL_STYLE_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 6 ] \
        || fail 'scroll style native bridge case inventory differs'
    require_exact_fixed_receipt \
        'EDGE_THICKNESS_WIRE_DART=pass cases=5 native_errors=9 error=RESULT_ERROR failed_state=preserved retry=durable bounds=refused no_peer_started=true' \
        'edge thickness generated native bridge outcomes'
    for case_name in committed_roundtrip failed_write_retry unreadable_source_retry invalid_values missing_session; do
        require_exact_fixed_receipt "EDGE_THICKNESS_WIRE_DART_CASE=pass name=$case_name" \
            "edge thickness native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'EDGE_THICKNESS_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 5 ] \
        || fail 'edge thickness native bridge case inventory differs'
    require_exact_fixed_receipt \
        'REVERSE_WHEEL_EXPORT_BEFORE=observed normal_return=true cache_without_commit=true files_preserved=true' \
        'historical reverse mouse wheel cache publication after failed storage'
    require_exact_fixed_receipt \
        'REVERSE_WHEEL_EXPORT_NATIVE=observed failure_reported=true cache_preserved=true files_preserved=true retry_durable=true unreadable_refused=true invalid_read_refused=true missing_or_wrong_owner_refused=true unrelated_preserved=true mouse_commands=wheel-trackpad-move no_peer_started=true cleanup=joined' \
        'reverse mouse wheel persistence and command outcomes'
    require_exact_fixed_receipt \
        'REVERSE_WHEEL_WIRE_DART=pass cases=6 native_errors=7 error=RESULT_ERROR failed_state=preserved retry=durable source_failure=refused owner=exact invalid_read=refused default_override=durable no_peer_started=true' \
        'reverse mouse wheel generated native bridge outcomes'
    for case_name in committed_roundtrip failed_write_retry unreadable_source_retry missing_or_wrong_owner invalid_stored_value inherited_default; do
        require_exact_fixed_receipt "REVERSE_WHEEL_WIRE_DART_CASE=pass name=$case_name" \
            "reverse mouse wheel native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'REVERSE_WHEEL_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 6 ] \
        || fail 'reverse mouse wheel native bridge case inventory differs'
    require_exact_fixed_receipt \
        'VOICE_INPUT_WIRE_DART=pass cases=5 native_errors=3 error=RESULT_ERROR viewer=selected-and-default cm_failure=reported read_failure=reported retry=reported state=preserved config=unchanged' \
        'voice-call input native bridge outcomes'
    for case_name in viewer_selection viewer_default cm_missing_receiver cm_retry_preserves_viewer cm_read_failure; do
        require_exact_fixed_receipt "VOICE_INPUT_WIRE_DART_CASE=pass name=$case_name" \
            "voice-call input native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'VOICE_INPUT_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 5 ] \
        || fail 'voice-call input native bridge named case inventory differs'
    require_exact_fixed_receipt \
        'MODIFIER_INPUT_WIRE_DART=pass cases=5 native_errors=12 error=RESULT_ERROR owner=exact unconnected=refused cleanup=accepted no_peer_started=true' \
        'Flutter keyboard generated bridge outcomes'
    for case_name in round_owner modern_owner raw_owner legacy_owner cleanup_owner; do
        require_exact_fixed_receipt "MODIFIER_INPUT_WIRE_DART_CASE=pass name=$case_name" \
            "Flutter keyboard native bridge case $case_name"
    done
    [ "$(/usr/bin/grep -Fc 'MODIFIER_INPUT_WIRE_DART_CASE=' "$SERIAL_LOG")" -eq 5 ] \
        || fail 'Flutter keyboard native bridge case inventory differs'
    require_exact_fixed_receipt \
        "OPTION_ACK_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=14 target=linux-x86_64 scope=complete-parent-library-option-and-keyboard-outcomes rust=1.75.0 features=linux-pkg-config,flutter vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'option acknowledgement compilation and native result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'option acknowledgement cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = video-qos-controller ]; then
    mapfile -t video_qos_controller_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'VIDEO_QOS_CONTROLLER_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/video_qos_it-[0-9a-f]{16} tests=32 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#video_qos_controller_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'VIDEO_QOS_CONTROLLER_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'video QoS controller artifact receipt differs'
    require_exact_fixed_receipt \
        'VIDEO_QOS_ENCODER_OWNER=pass cases=11 available=11 passed=11 joined=11 stale=refused feedback=preserved retries=pass' \
        'codec calls release QoS ownership and reject stale display completion'
    require_exact_fixed_receipt \
        'VIDEO_QOS_BITRATE_STEP=complete cases=45 panics=0 budget_violations=0 failures=0' \
        'bitrate growth preserves its budget across the u32 domain'
    require_exact_fixed_receipt \
        'VIDEO_QOS_DISPLAY_BITRATE=complete growth_cases=6 budget_violations=0 metadata_failures=0 retirement_checks=9 retirement_failures=0' \
        'shared bitrate growth and metadata belong only to live display generations'
    require_exact_fixed_receipt \
        "VIDEO_QOS_CONTROLLER_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=32 target=linux-x86_64 scope=production-controller-and-quality-application rust=1.75.0 package=video_qos_it vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused video QoS controller compilation and native result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'video QoS controller cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = video-vpx ]; then
    mapfile -t video_vpx_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'VIDEO_VPX_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/scrap-[0-9a-f]{16} tests=28 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#video_vpx_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'VIDEO_VPX_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'VPX artifact receipt differs'
    vpx_artifact_sha=${video_vpx_artifacts[0]#*sha256=}
    vpx_artifact_sha=${vpx_artifact_sha%% *}
    require_exact_fixed_receipt \
        'VIDEO_VPX_BITRATE_NATIVE=complete calculations=9 panics=0 native_refusals=6 retries=6 failures=0' \
        'VPX bitrate arithmetic and native oversized-constructor rejection'
    require_exact_fixed_receipt \
        'VIDEO_VPX_FORMAT_NATIVE=pass bitstreams=2 refused=2 retries=4 pixels=exact' \
        'real VP9 unsupported format refusal and valid retry'
    require_exact_fixed_receipt \
        'VIDEO_VPX_FORMAT_NATIVE=pass descriptors=12 allowed=2 refused=10' \
        'native descriptor format and depth admission'
    require_exact_fixed_receipt \
        'VIDEO_VPX_REALTIME_NATIVE=pass combinations=6 inputs=48 current=48 tail=0 pixels=checked quality_changes=12' \
        'native VPX current pixels without end-of-stream flushing'
    require_exact_fixed_receipt \
        'VIDEO_VPX_RATE_CONTROL_NATIVE=pass combinations=6 paths=12 drop_control=checked empty_ordinals=equal invalid_inputs=12 forced_resume_pixels=96 tail=0' \
        'native VPX frame dropping, refusal and current-pixel recovery'
    require_exact_fixed_receipt \
        "SCREENSHOT_X11_NATIVE=complete cases=2 passed=2 artifact_sha256=$vpx_artifact_sha children=joined" \
        'actual X11 screenshot PNG pixel result'
    for depth in 24 16; do
        require_exact_fixed_receipt \
            "SCREENSHOT_X11_ALLOC_RESULT=pass depth=$depth first=OutOfMemory growth=OutOfMemory preserved=true retry=pass unchanged=WouldBlock warmed=allocation-free artifact_sha256=$vpx_artifact_sha children=joined" \
            'native capture cache allocation refusal and same-capture recovery'
    done
    require_exact_fixed_receipt \
        'SCREENSHOT_X11_ORACLE=pass controls=7 pixels=all alpha=checked crc=checked stream=bounded' \
        'independent screenshot PNG decoder controls'
    require_exact_fixed_receipt \
        "SCREENSHOT_PNG_ALLOC_RESULT=pass refusals=2 direct=OutOfMemory encoder=OutOfMemory prefix=preserved retry=pass byte_limit=preserved png_bytes=150 png_sha256=c7c832c6f1fc35388f04f5f19ac895e0c76ba2b8e694312a98a00906c233c10e rgba_sha256=fb968b0c17a4b04f7f7222b64188e13830711e9cfd30aac6f4e59e6768c0df6a artifact_sha256=$vpx_artifact_sha children=joined" \
        'native bounded PNG allocation refusal and healthy retry'
    for allocation_case in false:12 true:0; do
        require_exact_fixed_receipt \
            "VIDEO_RGB_ALLOC_RESULT=pass warmed=${allocation_case%:*} combinations=12 refusals=${allocation_case#*:} pixels=exact state=preserved artifact_sha256=$vpx_artifact_sha children=joined" \
            'native decoded-image allocation and preserved-output result'
    done
    for operation in construct read; do
        require_exact_fixed_receipt \
            "CAPTURE_METADATA_RESULT=pass operation=$operation stride=16 allocations=0 pixels=exact artifact_sha256=$vpx_artifact_sha children=joined" \
            'native capture metadata without heap allocation'
    done
    require_exact_fixed_receipt \
        "CAPTURE_METADATA_RESULT=pass operation=convert combinations=9 allocations=0 pixels=exact unsupported=3 artifact_sha256=$vpx_artifact_sha children=joined" \
        'native warmed capture conversion without diagnostic allocation'
    require_exact_fixed_receipt \
        "CAPTURE_METADATA_RESULT=pass operation=format combinations=3 allocations=0 pixels=exact samples=6528 snapshot=preserved artifact_sha256=$vpx_artifact_sha children=joined" \
        'native encoder format acquisition and snapshot copy without allocation'
    require_exact_fixed_receipt \
        "CAPTURE_METADATA_RESULT=pass operation=layout independent_v_stride=true invalid=19 storage_bytes=56 pixels=exact state=preserved artifact_sha256=$vpx_artifact_sha children=joined" \
        'native YUV plane ownership and independent stride'
    for allocation_case in output:9 intermediate:3; do
        combinations=${allocation_case#*:}
        require_exact_fixed_receipt \
            "CAPTURE_METADATA_RESULT=pass operation=${allocation_case%:*} combinations=$combinations refusals=$combinations pixels=exact state=preserved retries=$combinations warmed=allocation-free artifact_sha256=$vpx_artifact_sha children=joined" \
            'native YUV storage refusal preservation and retry'
    done
    require_exact_fixed_receipt \
        "CAPTURE_METADATA_RESULT=pass operation=viewport combinations=9 mismatches=27 retries=27 pixels=36828 viewport=exact buffers=preserved artifact_sha256=$vpx_artifact_sha children=joined" \
        'native captured-frame viewport refusal and healthy retry'
    require_exact_fixed_receipt \
        'YUV_TRACE_NATIVE=pass formats=3 samples=6 refused=31 unused_nv12=true allocations=0 buffers=preserved' \
        'native presentation-trace sampling with independent plane strides'
    require_exact_fixed_receipt \
        "VIDEO_MESSAGE_ALLOC_RESULT=pass combinations=3 refusals=9 recoveries=9 next_nonkeys=9 decoded=30 pixels=30720 tail=0 artifact_sha256=$vpx_artifact_sha children=joined" \
        'native encoded-message allocation refusal and keyframe recovery'
    require_exact_fixed_receipt \
        "VIDEO_VPX_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=28 target=linux-x86_64 scope=production-vpx-and-screenshot-pixel-conversion rust=1.75.0 package=scrap vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused VPX compilation and native result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'VPX cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = video-qos ]; then
    mapfile -t video_qos_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'VIDEO_QOS_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=23 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#video_qos_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'VIDEO_QOS_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'video QoS artifact receipt differs'
    require_exact_fixed_receipt \
        "VIDEO_QOS_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=23 target=linux-x86_64 scope=complete-parent-library-and-probe-recovery rust=1.75.0 features=linux-pkg-config vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'video QoS compilation and native result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'video QoS cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = resolution-parent ]; then
    mapfile -t resolution_parent_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'RESOLUTION_PARENT_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=3 unchanged=before-after execution_seconds=[0-9]+$'
    )
    [ "${#resolution_parent_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'RESOLUTION_PARENT_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'resolution parent artifact receipt differs'
    require_exact_fixed_receipt \
        "RESOLUTION_PARENT_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=3 target=linux-x86_64 scope=complete-parent-library-and-owned-result rust=1.75.0 features=linux-pkg-config vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'resolution parent compilation and native result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'resolution parent cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = linux-resolution-lifetime ]; then
    mapfile -t lifetime_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'LINUX_RESOLUTION_LIFETIME_ARTIFACT=pass sha256=[0-9a-f]{64} tests=24 unchanged=before-after$'
    )
    [ "${#lifetime_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'LINUX_RESOLUTION_LIFETIME_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'resolution-lifetime artifact receipt differs'
    require_exact_fixed_receipt \
        "LINUX_RESOLUTION_LIFETIME_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=24 target=linux-x86_64 scope=production-command-and-owned-work-components rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused Linux resolution-lifetime receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'resolution-lifetime cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = pake-allocation ]; then
    [ "$(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Ec 'PAKE_ALLOCATION_ARTIFACT=pass sha256=[0-9a-f]{64} tests=21 optimized=true unchanged=before-after$')" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'PAKE_ALLOCATION_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'PAKE allocation artifact receipt differs'
    require_exact_fixed_receipt \
        "PAKE_ALLOCATION_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=21 target=linux-x86_64 scope=production-generator-isk-mac-no-heap rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly cleanup=joined" \
        'PAKE allocation result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'PAKE allocation completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = pake-timing ]; then
    [ "$(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Ec 'PAKE_TIMING_ARTIFACT=pass sha256=[0-9a-f]{64} tests=1 optimized=true unchanged=before-after$')" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'PAKE_TIMING_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'PAKE timing artifact receipt differs'
    require_exact_fixed_receipt \
        "PAKE_TIMING_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=1 target=linux-x86_64 scope=optimized-primitive-timing rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly cleanup=joined" \
        'PAKE timing result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'PAKE timing completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [[ "$RUST_TEST_PROFILE" = pake-backend-default || "$RUST_TEST_PROFILE" = pake-backend-serial ]]; then
    [ "$(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Ec "PAKE_TIMING_BACKEND_ARTIFACT=pass selection=${RUST_TEST_PROFILE#pake-backend-} sha256=[0-9a-f]{64} tests=21 optimized=true unchanged=before-after$")" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'PAKE_TIMING_BACKEND_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'PAKE backend artifact receipt differs'
    require_exact_fixed_receipt \
        "PAKE_BACKEND_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE selection=${RUST_TEST_PROFILE#pake-backend-} tests=21 target=linux-x86_64 scope=optimized-backend-timing rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly cleanup=joined" \
        'PAKE backend result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'PAKE backend completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = windows-service-protocol ]; then
    [ "$(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Ec 'WINDOWS_SERVICE_PROTOCOL_ARTIFACT=pass sha256=[0-9a-f]{64} tests=7 unchanged=before-after$')" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'WINDOWS_SERVICE_PROTOCOL_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'Windows service protocol artifact receipt differs'
    require_exact_fixed_receipt \
        "WINDOWS_SERVICE_PROTOCOL_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=7 target=linux-x86_64 scope=production-framed-service-protocol transport=unix-socket-pair windows=unexecuted data=close-variant-fixture rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly cleanup=joined" \
        'Windows service protocol result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Windows service protocol completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = main-config-key ]; then
    [ "$(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Ec 'MAIN_CONFIG_KEY_ARTIFACT=pass sha256=[0-9a-f]{64} tests=3 unchanged=before-after$')" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'MAIN_CONFIG_KEY_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'main config-key artifact receipt differs'
    require_exact_fixed_receipt \
        "MAIN_CONFIG_KEY_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=3 target=linux-x86_64 scope=production-key-schema rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly cleanup=joined" \
        'main config-key result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'main config-key completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = language-selection ]; then
    [ "$(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Ec 'LANGUAGE_SELECTION_ARTIFACT=pass sha256=[0-9a-f]{64} tests=16 unchanged=before-after$')" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'LANGUAGE_SELECTION_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'language-selection artifact receipt differs'
    require_exact_fixed_receipt \
        "LANGUAGE_SELECTION_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=16 target=linux-x86_64 scope=production-translation config=fixture rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly cleanup=joined" \
        'language-selection result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'language-selection completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = windows-pointer ]; then
    [ "$(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Ec 'WINDOWS_POINTER_ARTIFACT=pass sha256=[0-9a-f]{64} tests=5 optimized=true overflow_checks=false unchanged=before-after$')" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'WINDOWS_POINTER_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'Windows pointer component artifact receipt differs'
    require_exact_fixed_receipt \
        "WINDOWS_POINTER_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=5 target=linux-x86_64 scope=production-normalization windows=unexecuted rust=1.75.0 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly cleanup=joined" \
        'Windows pointer component result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Windows pointer component completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = linux-resource-limits ]; then
    mapfile -t resource_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'LINUX_RESOURCE_LIMITS_ARTIFACT=pass sha256=[0-9a-f]{64} tests=1 cases=16 before_failed=5 before_controls=3 child_raises=10 unchanged=before-after$'
    )
    [ "${#resource_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'LINUX_RESOURCE_LIMITS_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'resource-limit artifact receipt differs'
    require_exact_fixed_receipt \
        "LINUX_RESOURCE_LIMITS_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=1 cases=16 before_failed=5 before_controls=3 child_raises=10 target=linux-x86_64 scope=production-linux-fd-initializer app=unexecuted rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" 'focused Linux resource-limit receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'resource-limit cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = linux-xrandr-query ]; then
    mapfile -t xrandr_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'LINUX_XRANDR_QUERY_ARTIFACT=pass sha256=[0-9a-f]{64} tests=21 unchanged=before-after$'
    )
    [ "${#xrandr_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'LINUX_XRANDR_QUERY_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'xrandr-query artifact receipt is absent, malformed or duplicated'
    require_exact_fixed_receipt \
        "LINUX_XRANDR_QUERY_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=21 target=linux-x86_64 scope=production-query-result-and-output-identity rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused Linux xrandr-query receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'xrandr-query cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ] && [ "$RUST_TEST_PROFILE" = installer-package ]; then
    mapfile -t installer_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'INSTALLER_PACKAGE_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/installer_package-[0-9a-f]{16} tests=16 unchanged=before-after$'
    )
    [ "${#installer_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'INSTALLER_PACKAGE_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'installer package artifact receipt is absent, malformed or duplicated'
    installer_before=${installer_artifacts[0]/INSTALLER_PACKAGE_ARTIFACT=pass /INSTALLER_PACKAGE_ARTIFACT_BEFORE=}
    installer_before=${installer_before% tests=16 unchanged=before-after}
    require_exact_fixed_receipt "$installer_before" 'installer package artifact before execution'
    mapfile -t wrapper_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'INSTALLER_WRAPPER_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/rustdesk_portable_packer-[0-9a-f]{16} tests=2 unchanged=before-after$'
    )
    [ "${#wrapper_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'INSTALLER_WRAPPER_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'installer wrapper artifact receipt is absent, malformed or duplicated'
    wrapper_before=${wrapper_artifacts[0]/INSTALLER_WRAPPER_ARTIFACT=pass /INSTALLER_WRAPPER_ARTIFACT_BEFORE=}
    wrapper_before=${wrapper_before% tests=2 unchanged=before-after}
    require_exact_fixed_receipt "$wrapper_before" 'installer wrapper artifact before execution'
    require_exact_fixed_receipt \
        "INSTALLER_PACKAGE_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=18 target=linux-x86_64 scope=production-encoder-decoder-and-cli-contract windows=unexecuted rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused installer package receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'installer package cloud-init completion'
elif [ "$MODE" = android-rust-lifecycle-tests ]; then
    mapfile -t clipboard_decode_artifacts < <(
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
            'CLIPBOARD_DECODE_ARTIFACT=pass sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/librustdesk-[0-9a-f]{16} tests=13 unchanged=before-after$'
    )
    [ "${#clipboard_decode_artifacts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'CLIPBOARD_DECODE_ARTIFACT=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'clipboard decode artifact receipt is absent, malformed or duplicated'
    clipboard_decode_before=${clipboard_decode_artifacts[0]/CLIPBOARD_DECODE_ARTIFACT=pass /CLIPBOARD_DECODE_ARTIFACT_BEFORE=}
    clipboard_decode_before=${clipboard_decode_before% tests=13 unchanged=before-after}
    require_exact_fixed_receipt "$clipboard_decode_before" 'clipboard decode artifact before execution'
    if [ "$RUST_TEST_PROFILE" = clipboard ]; then
        clipboard_write_sha=${clipboard_decode_artifacts[0]#*sha256=}
        clipboard_write_sha=${clipboard_write_sha%% *}
        require_exact_fixed_receipt \
            "CLIPBOARD_WRITE_NATIVE=pass tests=8 artifact_sha256=$clipboard_write_sha queue=production native=x11 retired=unchanged live=published cleanup=joined" \
            'native clipboard write ownership receipt'
        require_exact_fixed_receipt \
            "CLIPBOARD_WRITE_ARTIFACT=pass sha256=$clipboard_write_sha tests=14 unchanged=before-after" \
            'clipboard write ownership artifact receipt'
        require_exact_fixed_receipt \
            "SCREENSHOT_ACTION_ARTIFACT=observed sha256=$clipboard_write_sha tests=7 exit_code=0 unchanged=before-after" \
            'screenshot action artifact receipt'
        require_exact_fixed_receipt \
            "CLIPBOARD_DECODE_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=34 target=linux-x86_64 scope=production-clipboard-sanitizer-and-write-owner rust=1.75.0 vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
            'focused clipboard decode receipt'
    else
        for label in COMPRESS TERMINAL; do
            artifact_prefix=compress
            [ "$label" != TERMINAL ] || artifact_prefix=librustdesk
            mapfile -t decode_artifacts < <(
                /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE \
                    "${label}_DECODE_ARTIFACT=observed sha256=[0-9a-f]{64} executable=/cargo-target/debug/deps/$artifact_prefix-[0-9a-f]{16} status=0 unchanged=before-after$"
            )
            [ "${#decode_artifacts[@]}" -eq 1 ] \
                && [ "$(/usr/bin/grep -Fc "${label}_DECODE_ARTIFACT=" "$SERIAL_LOG")" -eq 1 ] \
                || fail 'compressed-data artifact receipt is absent, malformed or duplicated'
            decode_before=${decode_artifacts[0]/_DECODE_ARTIFACT=observed /_DECODE_ARTIFACT_BEFORE=}
            decode_before=${decode_before% status=0 unchanged=before-after}
            require_exact_fixed_receipt "$decode_before" 'compressed-data artifact before execution'
        done
        require_exact_fixed_receipt \
            "ANDROID_RUST_LIFECYCLE_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE tests=102 target=linux-x86_64 scope=listener-generation-child-convergence-exact-resource-owners-typed-viewer-keying-software-rgba-mailbox-cm-file-framing-and-admission-linux-service-uid-selection-terminal-cursor-decode rust=1.75.0 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION llvm=15.0.6 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE bridge_builder=$DEB_BUILDER_CONFIG_ID devcheck_index=$DEV_CHECK_IMAGE_ID devcheck_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly generated_bridge=readonly target_dir=private-ephemeral offline_canary=pass root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
            'focused Android Rust-lifecycle receipt'
    fi
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused Android Rust-lifecycle cloud-init completion marker'
elif [ "$MODE" = android-rust-target-check ]; then
    require_exact_fixed_receipt \
        "VERIFIER_VM_ENTRY_AUTHORITY=pass uid=1000 gid=1000 network=none docker=$VERIFIER_VM_DOCKER_VERSION channel=guest-unix peer=pid-bound config=root-readonly daemon=vm-root" \
        'Android Rust target-check entry-authority receipt'
    require_exact_fixed_receipt \
        'ANDROID-RUST-CHECK: aarch64 Android Rust library is GREEN' \
        'Android Rust target-check production verdict'
    require_exact_fixed_receipt \
        "ANDROID_RUST_TARGET_VM=pass commit=$RUST_TEST_SOURCE_COMMIT tree=$RUST_TEST_SOURCE_TREE target=aarch64-linux-android profile=focused-target-check builder_index=$ANDROID_BUILDER_IMAGE_ID builder_runtime=$ANDROID_BUILDER_CONFIG_ID vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_PUB_CACHE_CLOSURE_V1 uid=1000 gid=1000 root=refused foreign=refused vm_network=none container_network=none inputs=readonly-landlocked source=exact-pushed offline_canary=pass cleanup=joined" \
        'Android Rust target-check VM receipt'
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'Android Rust target-check cloud-init completion marker'
elif [ "$MODE" = apple-conform ]; then
    require_exact_fixed_receipt \
        "loaded and verified apple-check $APPLE_CHECK_IMAGE_ID" \
        'Apple verifier image load receipt'
    require_exact_fixed_receipt \
        'Apple verifier authority architecture: PASS (VM-only Docker path; exact-image/three-target shape; full workload has an isolated mode)' \
        'Apple verifier authority architecture receipt'
    if [ "$APPLE_CURSOR_ONLY" -eq 1 ]; then
        require_exact_fixed_receipt \
            '== apple-cursor-compile PASS ==' 'macOS cursor compile verdict'
        require_exact_fixed_receipt \
            'MACOS_CURSOR_COMPONENT_COMPILE=pass targets=2 bindings=real protobuf=generated sdk_shim=none linking=not-run native=false cleanup=joined' \
            'actual two-target cursor compiler receipt'
        require_exact_fixed_receipt \
            "APPLE_CURSOR_COMPILE_VM=pass commit=$APPLE_SOURCE_COMMIT tree=$APPLE_SOURCE_TREE targets=2 image=$APPLE_CHECK_IMAGE_ID runtime=$APPLE_CHECK_IMAGE_CONFIG_ID vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 uid=4000 gid=4000 nofile=524544 vm_network=none container_network=none root=refused foreign=refused caller=refused source=exact-pushed-readonly inputs=readonly-landlocked evidence=component-compile-not-native cleanup=joined" \
            'macOS cursor compile VM receipt'
    elif [ "$APPLE_FILE_MODE_ONLY" -eq 1 ]; then
        require_exact_fixed_receipt \
            '== apple-file-mode-compile PASS ==' 'macOS file-mode compile verdict'
        require_exact_fixed_receipt \
            'MACOS_FILE_MODE_COMPONENT_COMPILE=pass targets=2 cases=7 negatives=14 libc=root-locked parser=syn sdk_shim=none linking=not-run native=false cleanup=joined' \
            'actual two-target file-mode compiler receipt'
        require_exact_fixed_receipt \
            "APPLE_FILE_MODE_COMPILE_VM=pass commit=$APPLE_SOURCE_COMMIT tree=$APPLE_SOURCE_TREE targets=2 cases=7 negatives=14 image=$APPLE_CHECK_IMAGE_ID runtime=$APPLE_CHECK_IMAGE_CONFIG_ID vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 uid=4000 gid=4000 nofile=524544 vm_network=none container_network=none root=refused foreign=refused caller=refused source=exact-pushed-readonly inputs=readonly-landlocked evidence=component-compile-not-native cleanup=joined" \
            'macOS file-mode compile VM receipt'
    else
        require_exact_fixed_receipt \
            '== apple-conform-check PASS ==' \
            'Apple source-conformance verdict'
        require_exact_fixed_receipt \
            "APPLE_CONFORM_VM=pass commit=$APPLE_SOURCE_COMMIT tree=$APPLE_SOURCE_TREE targets=3 image=$APPLE_CHECK_IMAGE_ID runtime=$APPLE_CHECK_IMAGE_CONFIG_ID vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 uid=4000 gid=4000 nofile=524544 vm_network=none container_network=none root=refused foreign=refused caller=refused source=exact-pushed-readonly inputs=readonly-landlocked evidence=source-conformance-not-native cleanup=joined" \
            'Apple-conformance VM receipt'
    fi
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'Apple-conformance cloud-init completion marker'
elif [ "$MODE" = android-owner-tests ]; then
    require_exact_fixed_receipt \
        "ANDROID_OWNER_STATE_VM=pass commit=$ANDROID_OWNER_SOURCE_COMMIT tree=$ANDROID_OWNER_SOURCE_TREE classes=11 scenarios=19 assertions=411 kotlin=$ANDROID_KOTLIN_VERSION builder_index=$ANDROID_BUILDER_IMAGE_ID builder_runtime=$ANDROID_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none compiler_inputs=verified-copy-readonly root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'focused Android owner-state test receipt'
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused Android owner-state cloud-init completion marker'
elif [ "$MODE" = android-peer-build ]; then
    if [ "$SERVER_GUESS_LIMITER" -eq 1 ]; then
        require_exact_fixed_receipt \
            'VERIFIER_VM_RUN_ADMISSION=pass retained=refused file=refused symlink=refused lock=refused unsafe=refused concurrent=16 winners=1 overlap=2 writer=alone cross_root_marker=refused active_lock=retained engine_capsule=refused cleanup=joined' \
            'native run-admission and cache-preservation regression'
        require_exact_fixed_receipt \
            'SERVER_GUESS_LIMITER=pass auth=cpace eof=12 threshold=10 unrelated=keyed checkpoints=0,20,40 recovered=64s server=same listener=same cleanup=server-joined' \
            'native server limiter threshold, source isolation and real-window recovery'
    elif [ "$SERVICE_ARTIFACT_ONLY" -eq 1 ]; then
        require_exact_fixed_receipt \
            'LINUX_SERVICE_ARTIFACT_BUILD=pass files=7 product=not-run' \
            'bounded Linux service artifact compilation'
    elif [ "$PEER_BUILD_PROFILE" = bounded ]; then
        require_exact_fixed_receipt \
            'FILE_TYPE_REPLAY=pass auth=cpace session=filetransfer unsupported=7 job=17013 generic=150001-bytes digest=confirmed done=once barrier=passed network=container-loopback cleanup=server-joined' \
            'Linux service peer file-type admission and same-ID recovery'
        require_exact_fixed_receipt \
            'FILE_SOURCE_REPLAY=pass auth=cpace session=filetransfer swap=after-admission first=150001-bytes error=once file=1 false_done=absent restored=2 barrier=passed recovery=150001-bytes cleanup=server-joined' \
            'Linux service peer source replacement and same-connection recovery'
    fi
    mapfile -t peer_artifact_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_PEER_ARTIFACT_PREPARED=pass commit=$ANDROID_EMULATOR_SOURCE_COMMIT tree=$ANDROID_EMULATOR_SOURCE_TREE pending=[.]android-peer-pending-[0-9a-f]{64} manifest_sha256=[0-9a-f]{64} builder=$DEV_CHECK_IMAGE_CONFIG_ID vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 rust=1[.]75[.]0 files=7 network=none cleanup=joined" \
            "$SERIAL_LOG" || true
    )
    [ "${#peer_artifact_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android peer preparation receipt is absent or duplicated'; }
    [[ "${peer_artifact_receipts[0]}" =~ pending=([a-z0-9.-]+)[[:space:]]manifest_sha256=([0-9a-f]{64})[[:space:]]builder= ]] \
        || fail 'Android peer preparation receipt is malformed'
    ANDROID_ARTIFACT_PENDING=${BASH_REMATCH[1]}
    ANDROID_ARTIFACT_SHA256=${BASH_REMATCH[2]}
    require_exact_fixed_receipt "${peer_artifact_receipts[0]}" \
        'Android peer preparation receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' \
        'Android peer-build cloud-init completion marker'
    printf '%s\n' "${peer_artifact_receipts[0]}"
elif [ "$MODE" = cm-file-replay ]; then
    require_exact_fixed_receipt \
        "CM_FILE_PEER_BUILD=pass commit=$ANDROID_EMULATOR_SOURCE_COMMIT tree=$ANDROID_EMULATOR_SOURCE_TREE builder=$DEV_CHECK_IMAGE_CONFIG_ID files=11 network=none" \
        'CM file current-source peer build'
    if [ "$CM_DIRECTORY_DOWNLOAD" -eq 1 ]; then
        require_exact_fixed_receipt \
            'PRODUCTION_VIEWER_DIRECTORY_OK files=4 empty=2 nested=true unicode=true listing=exact done=once destination=exact-bytes source=preserved sidecars=absent teardown=joined' \
            'production viewer directory contents and finality'
        require_exact_fixed_receipt \
            'DIRECTORY_DOWNLOAD_REPLAY=pass auth=cpace viewer=production-session files=4 network=container-loopback cleanup=server-joined' \
            'directory download exact peer retirement'
    else
    require_exact_fixed_receipt \
        'PA_PRODUCTION_CM_REFUSAL=pass principal=same-uid-unrelated-process action=silent-connect result=eof-before-750ms endpoint=cm-owned-pa server=production network=container-loopback' \
        'production CM _pa wrong-peer refusal'
    require_exact_fixed_receipt \
        'PA_PRODUCTION_PAIR=pass auth=cpace cm=exact-child source=private-monitor signal=nonzero-opus viewer=remote video=decoded network=container-loopback cleanup=server-motion-xvfb-joined' \
        'production CM authorized PulseAudio capture'
    require_exact_fixed_receipt \
        'PA_RUNTIME_PRODUCT_PAIR=pass daemon=16.1 source=rd_pa_test.monitor signal=sine440 network=none uid=1000 cleanup=joined' \
        'private PulseAudio product-pair finality'
    require_exact_fixed_receipt \
        'CM_FILE_REPLAY=pass auth=cpace cm=post-login-dir prelogin-create=refused postlogin-create=committed premature-write=refused-cleaned short-write=refused-cleaned committed-write=exact-bytes multi-file-write=two-files-four-blocks-exact-bytes peer-error=reported-cleaned cancel=directory-barrier-cleaned owner-loss=staged-then-cleaned reconnect=new-owner-exact-bytes live-owner=contender-refused-first-commit same-peer-overlap=successor-serves-after-predecessor-retire sidecar-collision=refused-preserved cleanup-failure=reported-replacement-preserved digest-cleanup-failure=reported-replacement-preserved direct-read-open-error=terminal-once direct-read-after-error=digest-confirmed-150001-bytes-done-once viewer-download=production-session-exact-bytes viewer-digest-symlink=terminal-preserved viewer-after-refusal=new-connection-exact-bytes network=container-loopback cleanup=server-joined' \
        'CM file production transaction'
    fi
    require_exact_fixed_receipt \
        "CM_FILE_REPLAY_VM=pass commit=$ANDROID_EMULATOR_SOURCE_COMMIT tree=$ANDROID_EMULATOR_SOURCE_TREE builder=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none build=guest-disposable cleanup=joined" \
        'CM file replay guest finality'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' \
        'CM file replay cloud-init completion marker'
elif [ "$MODE" = android-emulator-boot ]; then
    require_android_renderer_receipt
    if [ "$ANDROID_STORAGE_TESTS" -eq 1 ]; then
        require_exact_fixed_receipt \
            'ANDROID_STORAGE_KEY_NATIVE=pass cases=8 processes=2 provider=AndroidKeyStore uid=application apk=source-bound cleanup=uninstalled' \
            'Android storage-key native behavior'
    fi
    require_exact_fixed_receipt \
        "ANDROID_EMULATOR_BOOT_VM=pass commit=$ANDROID_EMULATOR_SOURCE_COMMIT tree=$ANDROID_EMULATOR_SOURCE_TREE emulator=$ANDROID_EMULATOR_VERSION api=$ANDROID_EMULATOR_SYSTEM_IMAGE_API abi=x86_64 acceleration=kvm-nested gpu=swiftshader runtime_index=$DEV_CHECK_IMAGE_ID runtime_config=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none inputs=readonly-landlocked root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined" \
        'Android emulator boot VM receipt'
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'Android emulator boot cloud-init completion marker'
elif [ "$MODE" = android-emulator-app ]; then
    require_android_renderer_receipt
    mapfile -t android_artifact_receipts < <(
        /usr/bin/grep -Eo \
            'ANDROID_EMULATOR_ARTIFACT_PREPARED=pass pending=\.android-x86_64-test-output-pending-[0-9a-f]{64} destination=android-x86_64-test apk_sha256=[0-9a-f]{64} test_sha256=[0-9a-f]{64} signing=test-only publication=atomic-no-clobber' \
            "$SERIAL_LOG" || true
    )
    [ "${#android_artifact_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android artifact preparation receipt is absent or duplicated'; }
    [[ "${android_artifact_receipts[0]}" =~ ^ANDROID_EMULATOR_ARTIFACT_PREPARED=pass\ pending=(\.android-x86_64-test-output-pending-[0-9a-f]{64})\ destination=android-x86_64-test\ apk_sha256=([0-9a-f]{64})\ test_sha256=([0-9a-f]{64})\ signing=test-only\ publication=atomic-no-clobber$ ]] \
        || fail 'Android artifact preparation receipt is malformed'
    ANDROID_ARTIFACT_PENDING=${BASH_REMATCH[1]}
    ANDROID_ARTIFACT_SHA256=${BASH_REMATCH[2]}
    ANDROID_TEST_APK_SHA256=${BASH_REMATCH[3]}
    mapfile -t android_test_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_EMULATOR_INSTRUMENTATION_PACKAGE=pass sha256=$ANDROID_TEST_APK_SHA256 package=com[.]carriez[.]flutter_hbb[.]test signer=[0-9A-F]{64} dex=present" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_test_receipts[@]}" -eq 1 ] \
        && [ "$(/usr/bin/grep -Fc 'ANDROID_EMULATOR_INSTRUMENTATION_PACKAGE=' "$SERIAL_LOG")" -eq 1 ] \
        || fail 'Android instrumentation package receipt is absent, malformed, or duplicated'
    require_exact_fixed_receipt \
        'ANDROID_EMULATOR_INSTRUMENTATION_SMOKE=pass target=com.carriez.flutter_hbb runner=ControlledCmStopInstrumentation process=main result=ok' \
        'installed Android instrumentation process smoke'
    require_exact_fixed_receipt \
        "ANDROID_EMULATOR_APP_CHECK=pass apk_sha256=$ANDROID_ARTIFACT_SHA256 artifact=prepared-test-only source=exact-archive target=x86_64-linux-android builder=$ANDROID_BUILDER_CONFIG_ID runtime=$DEV_CHECK_IMAGE_CONFIG_ID vm_network=none container_network=none inputs=readonly cleanup=joined" \
        'Android emulator app-check receipt'
    require_exact_fixed_receipt \
        "ANDROID_EMULATOR_APP_VM=pass commit=$ANDROID_EMULATOR_SOURCE_COMMIT tree=$ANDROID_EMULATOR_SOURCE_TREE target=x86_64-linux-android emulator=$ANDROID_EMULATOR_VERSION api=$ANDROID_EMULATOR_SYSTEM_IMAGE_API builder_index=$ANDROID_BUILDER_IMAGE_ID builder_runtime=$ANDROID_BUILDER_CONFIG_ID runtime_index=$DEV_CHECK_IMAGE_ID runtime_config=$DEV_CHECK_IMAGE_CONFIG_ID apk_sha256=$ANDROID_ARTIFACT_SHA256 signing=test-only artifact=prepared-test-only output=writable-landlocked uid=1000 gid=1000 vm_network=none container_network=none inputs=readonly-landlocked source=exact-pushed cleanup=joined" \
        'Android emulator app VM receipt'
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'Android emulator app cloud-init completion marker'
elif [ "$MODE" = android-emulator-runtime ]; then
    require_android_renderer_receipt
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        require_exact_fixed_receipt \
            "ANDROID_PEER_ARTIFACT_ADMITTED=pass commit=$ANDROID_RUNTIME_PEER_COMMIT tree=$ANDROID_RUNTIME_PEER_TREE manifest_sha256=$ANDROID_RUNTIME_PEER_MANIFEST_SHA256 builder=$DEV_CHECK_IMAGE_CONFIG_ID files=7 build=absent execution=readonly-guest-copy" \
            'source-bound production peer admission receipt'
    fi
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
        mapfile -t android_provider_receipts < <(/usr/bin/grep -Eo \
            "ANDROID_PEER_INPUT_PROVIDER_PREPARED=pass sha256=[0-9a-f]{64} bytes=[1-9][0-9]* source_commit=$ANDROID_EMULATOR_SOURCE_COMMIT source_sha256=[0-9a-f]{64} builds=2 equality=bytes root=disposable-guest-only" \
            "$SERIAL_LOG" || true)
        [ "${#android_provider_receipts[@]}" -eq 1 ] \
            || fail 'Android peer input-provider preparation is absent or duplicated'
        android_provider_sha=${android_provider_receipts[0]#*sha256=}
        android_provider_sha=${android_provider_sha%% *}
        require_exact_fixed_receipt \
            "ANDROID_PEER_INPUT_PROVIDER_OBSERVED=pass sha256=$android_provider_sha unchanged=before-after mapping=owned-server cleanup=joined" \
            'Android peer protected input-provider execution'
        require_exact_fixed_receipt \
            'ANDROID_PEER_AUDIO=pass daemon=16.1 signal=sine440 monitor=pacat-native captures=13 scope=native-stream cleanup=joined' \
            'Android peer native recording and private audio fixture retirement'
        require_exact_fixed_receipt \
            'ANDROID_PEER_STATIC_COMPLETE cycles=8 failures=0 source=resumed observer=actual-pixels deadline_ms=2500 hold_ms=5000' \
            'Android final static screen delivery without reconnect'
        for audio_phase in before-peer after-peer; do
            require_exact_fixed_receipt \
                "ANDROID_PEER_AUDIO_EMPTY=pass phase=$audio_phase recordings=0" \
                'Android peer audio lifetime boundary'
        done
        printf '%s\n' "${android_provider_receipts[0]}"
        android_frame_source_sha="$(git_closed -C "$REPO_ROOT" cat-file blob \
            "$ANDROID_EMULATOR_SOURCE_COMMIT:scripts/flutter-peer-source-x11.c" \
            | /usr/bin/sha256sum | /usr/bin/awk '{ print $1 }')" \
            || fail 'cannot resolve committed Android display fixture source'
        mapfile -t android_frame_source_receipts < <(/usr/bin/grep -Eo \
            "X11_FRAME_SOURCE_BUILD=pass source_sha256=$android_frame_source_sha sha256=[0-9a-f]{64} bytes=[1-9][0-9]* copies=2 equality=byte-identical network=none output=private" \
            "$SERIAL_LOG" || true)
        [ "${#android_frame_source_receipts[@]}" -eq 1 ] \
            || fail 'independent Android display fixture receipt is absent or duplicated'
        printf '%s\n' "${android_frame_source_receipts[0]}"
    fi
    require_exact_fixed_receipt \
        "VERIFIER_VM_ENTRY_AUTHORITY=pass uid=1000 gid=1000 network=none docker=$VERIFIER_VM_DOCKER_VERSION channel=guest-unix peer=pid-bound config=root-readonly daemon=vm-root" \
        'Android emulator runtime entry-authority receipt'
    mapfile -t android_runtime_apk_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_EMULATOR_APK=pass sha256=$ANDROID_RUNTIME_APK_SHA256 package=com\\.carriez\\.flutter_hbb abi=x86_64 native_libraries=[1-9][0-9]* signer=[0-9A-F]{64} signing=test-only" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_runtime_apk_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android runtime APK receipt is absent or duplicated'; }
    require_exact_fixed_receipt \
        'ANDROID_EMULATOR_INSTRUMENTATION_SMOKE=pass target=com.carriez.flutter_hbb runner=ControlledCmStopInstrumentation process=main result=ok' \
        'Android runtime instrumentation execution receipt'
    if [ "$ANDROID_RUNTIME_SCENARIO" != backup-transfer ] && [ "$ANDROID_RUNTIME_SCENARIO" != storage-reload ]; then
    mapfile -t android_recents_build_receipts < <(
        /usr/bin/grep -Eo \
            'ANDROID_RECENTS_GESTURE_BUILD=pass sha256=[0-9a-f]{64} source_sha256=[0-9a-f]{64} android_jar_sha256=[0-9a-f]{64} d8_sha256=[0-9a-f]{64} copies=2 equality=byte-identical network=none output=private-bind' \
            "$SERIAL_LOG" || true
    )
    [ "${#android_recents_build_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android Recents gesture-driver build receipt is absent or duplicated'; }
    [[ "${android_recents_build_receipts[0]}" =~ \
        sha256=([0-9a-f]{64})\ source_sha256= ]] \
        || fail 'Android Recents gesture-driver build receipt is malformed'
    android_recents_driver_sha256=${BASH_REMATCH[1]}
    mapfile -t android_recents_driver_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_RECENTS_GESTURE_DRIVER=pass sha256=$android_recents_driver_sha256 framework=android14-ui-automation-direct open=ui-automation-app-switch-key-display-0 events=12 steps=10 step_ms=16 wait_for_animations=false runtime_uiautomator_sha256=[0-9a-f]{64} device_path=/data/local/tmp/rustdesk-recents-dismiss\.jar" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_recents_driver_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android Recents gesture-driver stage receipt is absent or duplicated'; }
    [[ "${android_recents_driver_receipts[0]}" =~ \
        runtime_uiautomator_sha256=([0-9a-f]{64})\ device_path= ]] \
        || fail 'Android Recents gesture-driver runtime UiAutomator digest is malformed'
    android_recents_runtime_uiautomator_sha256=${BASH_REMATCH[1]}
    case "$ANDROID_RUNTIME_SCENARIO" in
        recents)
            android_recents_cycles=10
            android_recents_cycle_pattern='([1-9]|10)'
            ;;
        peer-lifecycle)
            android_recents_cycles=6
            android_recents_cycle_pattern='[1-6]'
            ;;
        controlled-cm)
            android_recents_cycles=1
            android_recents_cycle_pattern=1
            ;;
        *)
            android_recents_cycles=2
            android_recents_cycle_pattern='[12]'
            ;;
    esac
    mapfile -t android_recents_open_action_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_RECENTS_OPEN_ACTION=injected cycle=$android_recents_cycle_pattern task_id=[1-9][0-9]* mechanism=android14-ui-automation-app-switch-key keycode=187 events=2 display_id=0 source=keyboard device=virtual-keyboard wait_for_animations=false driver_elapsed_ms=[0-9]+ driver_sha256=$android_recents_driver_sha256" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_recents_open_action_receipts[@]}" -eq \
      "$android_recents_cycles" ] \
        || { /usr/bin/tail -n 320 "$SERIAL_LOG" >&2; fail 'Android Recents-open action receipt cardinality differs'; }
    for android_recents_open_action_receipt in \
        "${android_recents_open_action_receipts[@]}"; do
        [[ "$android_recents_open_action_receipt" =~ \
            driver_elapsed_ms=([0-9]+)\ driver_sha256= ]] \
            || fail 'Android Recents-open driver elapsed time is malformed'
        android_recents_open_elapsed_ms=${BASH_REMATCH[1]}
        [ "$android_recents_open_elapsed_ms" -le 5000 ] \
            || fail 'Android Recents-open driver elapsed time is outside its bound'
    done
    mapfile -t android_recents_action_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_RECENTS_DISMISS_ACTION=injected cycle=$android_recents_cycle_pattern task_id=[1-9][0-9]* bounds=[0-9]+,[0-9]+,[0-9]+,[0-9]+ start=[0-9]+,[0-9]+ end=[0-9]+,0 framework=android14-ui-automation-direct events=12 steps=10 step_ms=16 wait_for_animations=false driver_elapsed_ms=[0-9]+ driver_sha256=$android_recents_driver_sha256" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_recents_action_receipts[@]}" -eq "$android_recents_cycles" ] \
        || { /usr/bin/tail -n 320 "$SERIAL_LOG" >&2; fail 'Android Recents action receipt cardinality differs'; }
    android_recents_action_geometry_pattern='bounds=([0-9]+),([0-9]+),([0-9]+),([0-9]+) start=([0-9]+),([0-9]+) end=([0-9]+),0 '
    for android_recents_action_receipt in "${android_recents_action_receipts[@]}"; do
        [[ "$android_recents_action_receipt" =~ \
            $android_recents_action_geometry_pattern ]] \
            || fail 'Android Recents action geometry is malformed'
        android_recents_left=${BASH_REMATCH[1]}
        android_recents_top=${BASH_REMATCH[2]}
        android_recents_right=${BASH_REMATCH[3]}
        android_recents_bottom=${BASH_REMATCH[4]}
        android_recents_start_x=${BASH_REMATCH[5]}
        android_recents_start_y=${BASH_REMATCH[6]}
        android_recents_end_x=${BASH_REMATCH[7]}
        [ "$android_recents_right" -gt "$android_recents_left" ] \
            && [ "$android_recents_bottom" -gt "$android_recents_top" ] \
            && [ "$android_recents_start_x" -eq \
                 "$(((android_recents_left + android_recents_right) / 2))" ] \
            && [ "$android_recents_start_y" -eq \
                 "$(((android_recents_top + android_recents_bottom) / 2))" ] \
            && [ "$android_recents_end_x" -eq "$android_recents_start_x" ] \
            || fail 'Android Recents action did not use the exact visible-task center'
        [[ "$android_recents_action_receipt" =~ \
            driver_elapsed_ms=([0-9]+)\ driver_sha256= ]] \
            || fail 'Android Recents driver elapsed time is malformed'
        android_recents_driver_elapsed_ms=${BASH_REMATCH[1]}
        [ "$android_recents_driver_elapsed_ms" -ge 160 ] \
            && [ "$android_recents_driver_elapsed_ms" -le 5000 ] \
            || fail 'Android Recents driver elapsed time is outside its bound'
    done
    mapfile -t android_recents_outcome_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_RECENTS_DISMISS_OUTCOME=pass cycle=$android_recents_cycle_pattern task_id=[1-9][0-9]* actions=1" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_recents_outcome_receipts[@]}" -eq "$android_recents_cycles" ] \
        || { /usr/bin/tail -n 320 "$SERIAL_LOG" >&2; fail 'Android Recents outcome receipt cardinality differs'; }
    android_recents_task_ids=
    for android_recents_cycle in $(seq 1 "$android_recents_cycles"); do
        mapfile -t android_cycle_outcomes < <(printf '%s\n' \
            "${android_recents_outcome_receipts[@]}" | /usr/bin/grep -E \
            "^ANDROID_RECENTS_DISMISS_OUTCOME=pass cycle=$android_recents_cycle task_id=[1-9][0-9]* actions=1$" || true)
        [ "${#android_cycle_outcomes[@]}" -eq 1 ] \
            || fail "Android Recents cycle $android_recents_cycle outcome differs"
        [[ "${android_cycle_outcomes[0]}" =~ task_id=([1-9][0-9]*)\ actions=1$ ]] \
            || fail "Android Recents cycle $android_recents_cycle task binding is malformed"
        android_recents_task_id=${BASH_REMATCH[1]}
        [ "$(printf '%s\n' "${android_recents_open_action_receipts[@]}" | \
            /usr/bin/grep -Ec \
            "^ANDROID_RECENTS_OPEN_ACTION=injected cycle=$android_recents_cycle task_id=$android_recents_task_id mechanism=android14-ui-automation-app-switch-key keycode=187 events=2 display_id=0 source=keyboard device=virtual-keyboard wait_for_animations=false driver_elapsed_ms=[0-9]+ driver_sha256=$android_recents_driver_sha256$" || true)" -eq 1 ] \
            || fail "Android Recents cycle $android_recents_cycle open/outcome binding differs"
        [ "$(printf '%s\n' "${android_recents_action_receipts[@]}" | \
            /usr/bin/grep -Ec \
            "^ANDROID_RECENTS_DISMISS_ACTION=injected cycle=$android_recents_cycle task_id=$android_recents_task_id .* driver_sha256=$android_recents_driver_sha256$" || true)" -eq 1 ] \
            || fail "Android Recents cycle $android_recents_cycle action/outcome binding differs"
        case " $android_recents_task_ids " in
            *" $android_recents_task_id "*)
                fail "Android Recents cycle $android_recents_cycle reused a task ID"
                ;;
        esac
        android_recents_task_ids="${android_recents_task_ids:+$android_recents_task_ids }$android_recents_task_id"
    done
    fi
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
    require_exact_fixed_receipt \
        'ANDROID_EMULATOR_FRAME_ENDPOINT=pass connect=127.0.0.1:8554 bind=[::]:8554 namespace=isolated-no-external-link transport=grpc-unary network=container-none' \
        'Android emulator frame-endpoint receipt'
    if [ "$ANDROID_RUNTIME_EXTENSION" = --input-latency ] || [ "$ANDROID_RUNTIME_EXTENSION" = --input-recovery ]; then
        require_exact_fixed_receipt \
            'ANDROID_PEER_INPUT=pass trials=120 bootstrap=1 pixels=actual input=android-framework-keyboard response_limit_ms=2000 quiet_min_ms=200 observer_limit_ms=500 connection=retained source=resumed' \
            'Android framework input-to-visible response'
        if [ "$ANDROID_RUNTIME_EXTENSION" = --input-recovery ]; then
            require_exact_fixed_receipt \
                'ANDROID_PEER_INPUT_RECOVERY=pass cycles=2 outage_seconds=2,6 recovered_trials=80 pixels=actual connection=retained recovery_limit_ms=8000 drift_limit_ms=250 transport=adb-reverse-linux-tcp-leg impairment=retired' \
                'Android input recovery response'
            require_exact_fixed_receipt \
                'FLUTTER_PEER_NETEM_JOINED status=0 namespace=retired socket=removed' \
                'Android input impairment supervisor retirement'
        fi
    fi
    if [ "$ANDROID_RUNTIME_EXTENSION" = --soak ]; then
        require_exact_fixed_receipt \
            'ANDROID_PEER_SOAK=pass seconds=7200 observation=per-second age_limit_ms=2000 observer_limit_ms=500 gap_limit_ms=2000 drift_limit_ms=250 resources=rss-threads task=stable process=stable peer=stable logs=retained' \
            'uninterrupted two-hour Android soak receipt'
    fi
    if [ "$ANDROID_RUNTIME_EXTENSION" = --network-impairment ] || [ "$ANDROID_RUNTIME_EXTENSION" = --network-congestion ]; then
        android_network_cycles=6
        [ "$ANDROID_RUNTIME_EXTENSION" != --network-congestion ] || android_network_cycles=3
        require_exact_fixed_receipt \
            "ANDROID_PEER_NETWORK=pass cycles=$android_network_cycles pixels=actual connection=retained recovery_limit_ms=8000 drift_limit_ms=250 observer_limit_ms=500 transport=adb-reverse-linux-tcp-leg impairment=retired" \
            'Android network recovery receipt'
        require_exact_fixed_receipt \
            'FLUTTER_PEER_NETEM_JOINED status=0 namespace=retired socket=removed' \
            'Android impairment supervisor retirement'
    fi
    require_exact_fixed_receipt \
        'ANDROID_EMULATOR_FRAME_PARSER_SELF_TEST=pass format=counter32 source=monotonic-publication alias=refused' \
        'Android emulator frame-parser self-test receipt'
    require_exact_fixed_receipt \
        'ANDROID_EMULATOR_FRAME_OBSERVER_SELF_TEST=pass scenarios=10' \
        'Android emulator frame-observer self-test receipt'
    mapfile -t android_frame_observer_build_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_EMULATOR_FRAME_OBSERVER_BUILD=pass protoc=3\\.20\\.1 protobuf=3\\.22\\.3 grpc=1\\.57\\.0 jars=31 generated_sources=[1-9][0-9]* dependency_manifest_sha256=$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES_SHA256 network=container-loopback output=private-bind" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_frame_observer_build_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android frame-observer build receipt is absent or duplicated'; }
    mapfile -t android_frame_observer_receipts < <(
        /usr/bin/grep -Eo \
            'ANDROID_EMULATOR_FRAME_OBSERVER=pass endpoint=127\.0\.0\.1:8554 transport=grpc-unary interval_ms=100 deadline_ms=250 format=rgb888 orientation=bottom-up frames_received=[1-9][0-9]* frames_published=[1-9][0-9]* last_seq=[0-9]+ cleanup=joined' \
            "$SERIAL_LOG" || true
    )
    [ "${#android_frame_observer_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android frame-observer runtime receipt is absent or duplicated'; }
    fi
    mapfile -t android_runtime_app_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_EMULATOR_APP=pass emulator=37\\.1\\.11 api=34 abi=x86_64 package=com\\.carriez\\.flutter_hbb activity=MainActivity launch_wait=(ok|timeout) state=resumed process=stable-five-seconds apk_sha256=$ANDROID_RUNTIME_APK_SHA256 signing=test-only acceleration=kvm-nested gpu=swiftshader framebuffer=(480x800|800x480) selinux=Enforcing vm_network=none container_network=none cleanup=joined" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_runtime_app_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android runtime app receipt is absent or duplicated'; }
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ]; then
    require_exact_fixed_receipt \
        'ANDROID_RUNTIME_PROGRESS event=runtime-stage stage=controlled-cm-file result=pass initiator=linux-probe responder=android-mainservice auth=cpace login=filetransfer cm=admitted directory=reply transport=adb-forward-loopback forward_cleanup=removed password_transport=stdin' \
        'Android controlled-side CM file transaction'
    fi
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
    mapfile -t android_lifecycle_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_EMULATOR_LIFECYCLE=pass task_removals=6 task_result=removed service=foreground-preserved process=same-across-task-removal media_projection=ready-across-relaunch relaunch=resumed force_stop=process-and-service-stopped post_force_stop=new-process-service-stopped framework_anr=absent immersive_cling=(absent|dismissed-1) apk_sha256=$ANDROID_RUNTIME_APK_SHA256 vm_network=none container_network=none cleanup=joined" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_lifecycle_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android lifecycle runtime receipt is absent or duplicated'; }
    mapfile -t android_task_park_receipts < <(
        /usr/bin/grep -Eo \
            'ANDROID_PEER_TASK_PARK=pass samples=6 interval_seconds=20 elapsed_ms=[1-9][0-9]* task=absent process=stable service=foreground-preserved keyed_sessions=unchanged peer_connections=0' \
            "$SERIAL_LOG" || true
    )
    [ "${#android_task_park_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android removed-task hold receipt is absent or duplicated'; }
    [[ "${android_task_park_receipts[0]}" =~ elapsed_ms=([1-9][0-9]*)\ task=absent ]] \
        && [ "${BASH_REMATCH[1]}" -ge 120000 ] \
        && [ "${BASH_REMATCH[1]}" -le 180000 ] \
        || fail 'Android removed-task hold duration is outside its bounded schedule'
    printf '%s\n' "${android_task_park_receipts[@]}"
    mapfile -t android_initial_credential_receipts < <(
        /usr/bin/grep -Eo \
            'ANDROID_PEER_INITIAL_CREDENTIAL_PROMPT=pass reason=missing-credential observer=(exact|android-accessibility-prefix-240) observed_network_attempts=0 pre_session_failure_delta=0 key_failure_delta=0 keyed_session_delta=0 established=0 prompt_ms=[0-9]+ prompt_limit_ms=240000' \
            "$SERIAL_LOG" || true
    )
    [ "${#android_initial_credential_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android initial credential prompt receipt is absent or duplicated'; }
    mapfile -t android_presentation_stage_receipts < <(
        /usr/bin/grep -Eo \
            'ANDROID_PEER_PRESENTATION_STAGE=pass phase=(initial|warm-reconnect-[1-6]|task-relaunch-[1-6]) ordinal=([1-9]|1[0-3]) server_connection=[1-9][0-9]* display=[0-9]+ server_wire_generation=[1-9][0-9]* viewer_wire_generation=[1-9][0-9]* server_wall_ms=[1-9][0-9]* server_queue_us=[0-9]+ viewer_mailbox_generation=[1-9][0-9]* viewer_wall_ms=[1-9][0-9]* receive_to_admit_us=[0-9]+ admit_to_dequeue_us=[0-9]+ decode_us=[0-9]+ dart_session=[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12} publication=[1-9][0-9]* dart_wall_ms=[1-9][0-9]* event_queue_us=[0-9]+ take_us=[0-9]+ checkpoint_us=[0-9]+ decode_commit_us=[0-9]+ ui_finalize_us=[0-9]+ dart_total_us=[0-9]+ image_conversions_active=[1-3] image_conversions_waiting=([0-9]|[1-5][0-9]|6[0-4]) image_conversions_peak=[1-3] client_owner=[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}' \
            "$SERIAL_LOG" || true
    )
    [ "${#android_presentation_stage_receipts[@]}" -eq 13 ] \
        || { /usr/bin/tail -n 320 "$SERIAL_LOG" >&2; fail 'Android presentation-stage receipt cardinality differs'; }
    for android_phase_ordinal in 'initial 1' 'warm-reconnect-1 2' 'warm-reconnect-2 3' \
        'warm-reconnect-3 4' 'warm-reconnect-4 5' 'warm-reconnect-5 6' \
        'warm-reconnect-6 7' 'task-relaunch-1 8' 'task-relaunch-2 9' \
        'task-relaunch-3 10' 'task-relaunch-4 11' 'task-relaunch-5 12' \
        'task-relaunch-6 13'; do
        read -r android_phase android_ordinal <<<"$android_phase_ordinal"
        [ "$(printf '%s\n' "${android_presentation_stage_receipts[@]}" \
            | /usr/bin/grep -Ec "^ANDROID_PEER_PRESENTATION_STAGE=pass phase=$android_phase ordinal=$android_ordinal ")" -eq 1 ] \
            || fail "Android presentation-stage binding differs for $android_phase"
    done
    printf '%s\n' "${android_presentation_stage_receipts[@]}"
    mapfile -t android_resource_samples < <(
        /usr/bin/grep -Eo \
            'ANDROID_PEER_RESOURCE_SAMPLE=pass phase=(baseline|warm-reconnect-[1-6]|task-relaunch-[1-6]) ordinal=([0-9]|1[0-2]) rss_kib=[1-9][0-9]* threads=[1-9][0-9]* rss_growth_kib=[0-9]+ thread_growth=[0-9]+ handles=unobserved handle_reason=release-apk-nonroot-procfs-denied observer_survival=process-service-peer' \
            "$SERIAL_LOG" || true
    )
    [ "${#android_resource_samples[@]}" -eq 13 ] \
        || { /usr/bin/tail -n 320 "$SERIAL_LOG" >&2; fail 'Android resource-sample receipt cardinality differs'; }
    for android_phase_ordinal in 'baseline 0' 'warm-reconnect-1 1' 'warm-reconnect-2 2' \
        'warm-reconnect-3 3' 'warm-reconnect-4 4' 'warm-reconnect-5 5' \
        'warm-reconnect-6 6' 'task-relaunch-1 7' 'task-relaunch-2 8' \
        'task-relaunch-3 9' 'task-relaunch-4 10' 'task-relaunch-5 11' \
        'task-relaunch-6 12'; do
        read -r android_phase android_ordinal <<<"$android_phase_ordinal"
        [ "$(printf '%s\n' "${android_resource_samples[@]}" \
            | /usr/bin/grep -Ec "^ANDROID_PEER_RESOURCE_SAMPLE=pass phase=$android_phase ordinal=$android_ordinal ")" -eq 1 ] \
            || fail "Android resource-sample binding differs for $android_phase"
    done
    printf '%s\n' "${android_resource_samples[@]}"
    mapfile -t android_resource_bound_receipts < <(
        /usr/bin/grep -Eo \
            'ANDROID_PEER_RESOURCE_BOUND=partial samples=13 replacement_samples=12 rss_baseline_kib=[1-9][0-9]* rss_max_kib=[1-9][0-9]* rss_final_kib=[1-9][0-9]* rss_growth_max_kib=[0-9]+ rss_growth_limit_kib=131072 threads_baseline=[1-9][0-9]* threads_max=[1-9][0-9]* threads_final=[1-9][0-9]* thread_growth_max=[0-9]+ thread_growth_limit=8 handles=unobserved handle_bound=open handle_reason=release-apk-nonroot-procfs-denied observer_survival=process-service-peer' \
            "$SERIAL_LOG" || true
    )
    [ "${#android_resource_bound_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 320 "$SERIAL_LOG" >&2; fail 'Android aggregate resource-bound receipt cardinality differs'; }
    printf '%s\n' "${android_resource_bound_receipts[@]}"
    mapfile -t android_peer_lifecycle_receipts < <(
        /usr/bin/grep -Eo \
            "ANDROID_EMULATOR_PEER_LIFECYCLE=pass auth=cpace server=production address=127\\.0\\.0\\.1:22118 transport=adb-reverse-loopback service=foreground-preserved process=same-across-task-removal task_removals=6 old_sessions=closed replacements=6 warm_reconnects=6 warm_owner=preserved warm_recovery_max_ms=[0-9]+ initial_credential=missing-credential initial_credential_prompt_observer=(exact|android-accessibility-prefix-240) initial_credential_prompt_ms=[0-9]+ initial_credential_prompt_limit_ms=240000 initial_network_attempts=0 wrong_credential=peer-confirmation-unavailable-prompt wrong_attempts=1 auto_retry=absent credential_prompt_observer=(exact|android-accessibility-prefix-240) credential_prompt_ms=[0-9]+ credential_prompt_limit_ms=240000 auto_retry_observation_ms=140000 correct_credential_connection_ms=[0-9]+ credential_connection_limit_ms=240000 cached_connection_max_ms=[0-9]+ cached_connection_limit_ms=30000 initial_recovery_ms=[0-9]+ background_cycles=3 background_seconds=2,6,120 background_recovery_max_ms=[0-9]+ task_recovery_max_ms=[0-9]+ recovery_limit_ms=8000 freshness_max_ms=[0-9]+ freshness_limit_ms=2000 capture_max_ms=[0-9]+ capture_limit_ms=500 distinct_frames=(1[2-9]|[2-9][0-9]|[1-9][0-9]{2,}) resource_samples=13 resource_bound=partial-rss-threads handle_bound=open force_stop=baseline apk_sha256=$ANDROID_RUNTIME_APK_SHA256 vm_network=none container_network=none server_listener=127\\.0\\.0\\.1:21118 reverse_cleanup=removed x11=unix-only cleanup=joined" \
            "$SERIAL_LOG" || true
    )
    [ "${#android_peer_lifecycle_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android real-peer lifecycle receipt is absent or duplicated'; }
    printf '%s\n' "${android_peer_lifecycle_receipts[@]}"
        android_runtime_peer=production-loopback-cpace-changing-display
    elif [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ]; then
        require_exact_fixed_receipt \
            'ANDROID_RUNTIME_PROGRESS event=runtime-stage stage=controlled-cm-stop result=pass command=production-ui-stop service=absent process=same live_keyed_cm=closed fresh_keyed_cm=refused forward_cleanup=removed force_stop=absent' \
            'Android controlled-CM Stop transaction'
        require_exact_fixed_receipt \
            'ANDROID_RUNTIME_PROGRESS event=runtime-stage stage=controlled-cm-restart result=pass auth=cpace login=filetransfer cm=admitted directory=reply service=foreground process=same forward_cleanup=removed force_stop=absent' \
            'Android controlled-CM restart transaction'
        mapfile -t android_controlled_cm_receipts < <(
            /usr/bin/grep -Eo \
                "ANDROID_EMULATOR_CONTROLLED_CM=pass task_removals=1 service=foreground-across-task-relaunch-then-stopped process=same positive=filetransfer-dir-reply stopped=live-keyed-cm-closed-and-fresh-refused restart=filetransfer-dir-reply framework_anr=absent apk_sha256=$ANDROID_RUNTIME_APK_SHA256 vm_network=none container_network=none cleanup=joined" \
                "$SERIAL_LOG" || true
        )
        [ "${#android_controlled_cm_receipts[@]}" -eq 1 ] \
            || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'Android controlled-CM lifecycle receipt is absent or duplicated'; }
        android_runtime_peer=production-loopback-cpace-controlled-cm
    elif [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        require_exact_fixed_receipt \
            "ANDROID_STORAGE_RELOAD=pass generations=2 auth=before-after envelope=unchanged credential=unchanged restart=force-stop-and-ui-start observer=retired apk_sha256=$ANDROID_RUNTIME_APK_SHA256" \
            'Android complete-application encrypted storage reload'
        android_runtime_peer=production-loopback-cpace-storage-reload
    elif [ "$ANDROID_RUNTIME_SCENARIO" = backup-transfer ]; then
        require_exact_fixed_receipt \
            "ANDROID_BACKUP_NATIVE=pass domains=9 control=transferred-restored app=preflight-rejected-no-archive restore=control-only cloud=refused selinux=Enforcing apk_sha256=$ANDROID_RUNTIME_APK_SHA256 cleanup=fixtures-removed" \
            'native Android backup and transfer exclusion'
        android_runtime_peer=absent
    else
        mapfile -t android_recents_receipts < <(
            /usr/bin/grep -Eo \
                "ANDROID_EMULATOR_RECENTS=pass task_removals=10 actions=10 open_actions=10 task_ids=distinct open=ui-automation-app-switch-key-display-0 driver=android14-ui-automation-direct events=12 steps=10 step_ms=16 wait_for_animations=false runtime_uiautomator_sha256=$android_recents_runtime_uiautomator_sha256 driver_sha256=$android_recents_driver_sha256 framework_anr=absent service=never-started relaunch=resumed apk_sha256=$ANDROID_RUNTIME_APK_SHA256 vm_network=none container_network=none cleanup=joined" \
                "$SERIAL_LOG" || true
        )
        [ "${#android_recents_receipts[@]}" -eq 1 ] \
            && [ "$(/usr/bin/grep -Fc 'ANDROID_EMULATOR_RECENTS=' "$SERIAL_LOG")" -eq 1 ] \
            || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'focused Android Recents runtime receipt is absent or duplicated'; }
        android_runtime_peer=absent
    fi
    require_exact_fixed_receipt \
        "ANDROID_EMULATOR_RUNTIME_CHECK=pass scenario=$ANDROID_RUNTIME_SCENARIO artifact_commit=$ANDROID_RUNTIME_ARTIFACT_COMMIT apk_sha256=$ANDROID_RUNTIME_APK_SHA256 test_sha256=$ANDROID_TEST_APK_SHA256 signing=test-only package=com.carriez.flutter_hbb abi=x86_64 source=commit-bound-retained-artifact builder=$ANDROID_BUILDER_CONFIG_ID runtime=$DEV_CHECK_IMAGE_CONFIG_ID peer=$android_runtime_peer vm_network=none container_network=none inputs=readonly cleanup=joined" \
        'Android emulator runtime-check receipt'
    require_exact_fixed_receipt \
        "ANDROID_EMULATOR_RUNTIME_VM=pass scenario=$ANDROID_RUNTIME_SCENARIO harness_commit=$ANDROID_EMULATOR_SOURCE_COMMIT harness_tree=$ANDROID_EMULATOR_SOURCE_TREE artifact_commit=$ANDROID_RUNTIME_ARTIFACT_COMMIT artifact_tree=$ANDROID_RUNTIME_ARTIFACT_TREE apk_sha256=$ANDROID_RUNTIME_APK_SHA256 test_sha256=$ANDROID_TEST_APK_SHA256 target=x86_64-linux-android emulator=$ANDROID_EMULATOR_VERSION api=$ANDROID_EMULATOR_SYSTEM_IMAGE_API builder_index=$ANDROID_BUILDER_IMAGE_ID builder_runtime=$ANDROID_BUILDER_CONFIG_ID runtime_index=$DEV_CHECK_IMAGE_ID runtime_config=$DEV_CHECK_IMAGE_CONFIG_ID signing=test-only peer=$android_runtime_peer uid=1000 gid=1000 vm_network=none container_network=none inputs=readonly-landlocked artifact=readonly-landlocked source=exact-pushed cleanup=joined" \
        'Android emulator runtime VM receipt'
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'Android emulator runtime cloud-init completion marker'
elif [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
    mapfile -t app_artifact_receipts < <(
        /usr/bin/grep -Eo \
            "LINUX_FLUTTER_APP_PREPARED=pass commit=$FLUTTER_PEER_SOURCE_COMMIT tree=$FLUTTER_PEER_SOURCE_TREE pending=[.]linux-flutter-pending-[0-9a-f]{64} manifest_sha256=[0-9a-f]{64} recipe_sha256=$FLUTTER_APP_RECIPE_SHA256 epoch=$SOURCE_DATE_EPOCH_PIN drivers=excluded network=none containers=joined" \
            "$SERIAL_LOG" || true
    )
    [ "${#app_artifact_receipts[@]}" -eq 1 ] || fail 'actual Linux Flutter app preparation receipt is absent or duplicated'
    [[ "${app_artifact_receipts[0]}" =~ pending=([a-z0-9.-]+)[[:space:]]manifest_sha256=([0-9a-f]{64})[[:space:]]recipe_sha256= ]] \
        || fail 'actual Linux Flutter app preparation receipt is malformed'
    FLUTTER_APP_PENDING=${BASH_REMATCH[1]}
    FLUTTER_APP_MANIFEST_SHA256=${BASH_REMATCH[2]}
    require_exact_fixed_receipt "${app_artifact_receipts[0]}" 'actual Linux Flutter app preparation receipt'
    require_exact_fixed_receipt 'FLUTTER_APP_BUILD_LIMITS=pass cargo_jobs=2 memory_bytes=10737418240 swap_bytes=0' 'full-app compiler limits'
    mapfile -t app_resource_receipts < <(/usr/bin/grep '^FLUTTER_APP_BUILD_RESOURCES=' "$SERIAL_LOG" || true)
    [ "${#app_resource_receipts[@]}" -eq 1 ] \
        && [[ "${app_resource_receipts[0]}" =~ ^FLUTTER_APP_BUILD_RESOURCES=pass\ cargo_jobs=2\ memory_bytes=10737418240\ peak_bytes=([1-9][0-9]{0,10})\ swap_bytes=0\ oom=0\ oom_kill=0$ ]] \
        && [ "${BASH_REMATCH[1]}" -le 10737418240 ] \
        || fail 'full-app compiler resource observation differs'
    require_exact_fixed_receipt \
        "LINUX_FLUTTER_APP_BUILD_VM=pass commit=$FLUTTER_PEER_SOURCE_COMMIT tree=$FLUTTER_PEER_SOURCE_TREE archive=$FLUTTER_PEER_SOURCE_ARCHIVE_SHA256 flutter=$FLUTTER_PEER_FLUTTER_VERSION epoch=$SOURCE_DATE_EPOCH_PIN builder=$DEB_BUILDER_CONFIG_ID root=refused foreign=refused caller=refused network=none inputs=readonly-landlocked drivers=excluded cleanup=joined" \
        'Linux Flutter app build VM receipt'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'Linux Flutter app build cloud-init completion marker'
    printf '%s\n' "${app_artifact_receipts[0]}"
elif [ "$FLUTTER_INSTALLED_SETTINGS" -ne 0 ]; then
    if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 24 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_EXPIRED_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual input=viewer-xtest pixels=viewer-root samples=480 outage_ms=65000 cycles=3 reconnect=automatic old_socket=retired credential=preserved child=unchanged network=restored desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote natural transport expiry, automatic recovery and package lifecycle'
        require_exact_fixed_receipt \
            'FLUTTER_PEER_EXPIRED_RECOVERY_OK cycles=3 hold_ms=65000 reconnect_limit_ms=45000 freshness_recovery_ms=2500 samples=480 windows=4 drift_ms=250 baseline=fixed old_socket=retired new_socket=authenticated viewer=retained animation=continuous intervention=none resources=bounded' \
            'installed Remote natural expiry and original-envelope recovery'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_NETWORK_RETIRED=pass profiles=6 actor_wrong_role=refused observer=exact-child loopback=restored ingress=removed interface=removed socket=removed' \
            'installed Remote expiry network retirement'
        [ "$(/usr/bin/grep -c '^FLUTTER_PEER_INPUT_ANIMATION_OK ' "$SERIAL_LOG")" -eq 4 ] \
            && [ "$(/usr/bin/grep -c '^FLUTTER_PEER_INPUT_ANIMATION_SAMPLE ' "$SERIAL_LOG")" -eq 480 ] \
            && [ "$(/usr/bin/grep -c '^FLUTTER_PEER_EXPIRED_TRANSPORT ' "$SERIAL_LOG")" -eq 3 ] \
            && [ "$(/usr/bin/grep -c '^FLUTTER_PEER_EXPIRED_RECOVERY ' "$SERIAL_LOG")" -eq 3 ] \
            || fail 'installed Remote expiry observations absent or duplicated'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 23 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_INPUT_ANIMATION_CONGESTION_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual input=viewer-xtest pixels=viewer-root samples=480 animation=continuous impairment_cycles=3 connection=preserved credential=preserved child=unchanged network=restored desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote animation/input recovery and package lifecycle'
        require_exact_fixed_receipt \
            'FLUTTER_PEER_ANIMATION_CONGESTION_OK windows=4 samples=480 cycles=3 hold_ms=20000 recovery_limit_ms=2500 drift_ms=250 baseline=fixed animation=continuous connection=preserved' \
            'installed Remote animation/input original-baseline recovery'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_NETWORK_RETIRED=pass profiles=6 actor_wrong_role=refused observer=exact-child loopback=restored ingress=removed interface=removed socket=removed' \
            'installed Remote animation/input network retirement'
        [ "$(/usr/bin/grep -c '^FLUTTER_PEER_INPUT_ANIMATION_OK ' "$SERIAL_LOG")" -eq 4 ] \
            && [ "$(/usr/bin/grep -c '^FLUTTER_PEER_INPUT_ANIMATION_SAMPLE ' "$SERIAL_LOG")" -eq 480 ] \
            && [ "$(/usr/bin/grep -c '^FLUTTER_PEER_ANIMATION_RECOVERY_OK ' "$SERIAL_LOG")" -eq 3 ] \
            || fail 'installed Remote animation/input recovery observations absent or duplicated'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 22 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_INPUT_ANIMATION_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual input=viewer-xtest pixels=viewer-root samples=120 animation=continuous connection=preserved credential=preserved child=unchanged desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote concurrent animation/input and package lifecycle'
        [ "$(/usr/bin/grep -c '^FLUTTER_PEER_INPUT_ANIMATION_OK ' "$SERIAL_LOG")" -eq 1 ] \
            && [ "$(/usr/bin/grep -c '^FLUTTER_PEER_INPUT_ANIMATION_SAMPLE ' "$SERIAL_LOG")" -eq 120 ] \
            || fail 'installed Remote animation/input observations absent or duplicated'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 21 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_INPUT_CONGESTION_SOAK_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual input=viewer-xtest pixels=viewer-root samples=7320 healthy_duration_ms=14640000 impairment_cycles=12 recovery=preserved-connection credential=preserved child=unchanged network=restored desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote four-hour impaired input and package lifecycle'
        require_exact_fixed_receipt \
            'FLUTTER_PEER_INPUT_SOAK_OK baseline_ms=240000 duration_ms=14400000 windows=60 samples=7320 interval_ms=2000 deadline_ms=1000 p95_drift_ms=250 p99_drift_ms=250 stable_connection=true resources=bounded input=viewer-xtest pixels=viewer-root' \
            'installed Remote timed input and actual pixels without latency drift'
        require_exact_fixed_receipt \
            'FLUTTER_PEER_INPUT_CONGESTION_SOAK_OK rounds=4 cycles=12 windows=61 healthy_samples=7320 profiles=jitter,bandwidth,bandwidth-jitter hold_ms=20000 recovery_limit_ms=2500 healthy_duration_ms=14640000 baseline=fixed stable_connection=true resources=bounded' \
            'installed Remote repeated impairment and recovery over four hours'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_NETWORK_RETIRED=pass profiles=24 actor_wrong_role=refused observer=exact-child loopback=restored ingress=removed interface=removed socket=removed' \
            'installed Remote network controller retirement'
        [ "$(/usr/bin/grep -c '^FLUTTER_PEER_SOAK_SERVER_OK=' "$SERIAL_LOG")" -eq 1 ] \
            && [ "$(/usr/bin/grep -c '^LINUX_INSTALLED_SOAK_OBSERVER=' "$SERIAL_LOG")" -eq 1 ] \
            || fail 'installed Remote service resource observation is absent or duplicated'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 20 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_INPUT_SOAK_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual input=viewer-xtest pixels=viewer-root samples=7320 healthy_duration_ms=14640000 connection=preserved credential=preserved child=unchanged desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote four-hour input control and package lifecycle'
        require_exact_fixed_receipt \
            'FLUTTER_PEER_INPUT_SOAK_OK baseline_ms=240000 duration_ms=14400000 windows=60 samples=7320 interval_ms=2000 deadline_ms=1000 p95_drift_ms=250 p99_drift_ms=250 stable_connection=true resources=bounded input=viewer-xtest pixels=viewer-root' \
            'installed Remote timed input and actual pixels without latency drift'
        [ "$(/usr/bin/grep -c '^FLUTTER_PEER_SOAK_SERVER_OK=' "$SERIAL_LOG")" -eq 1 ] \
            || fail 'installed Remote service resource observation is absent or duplicated'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 18 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 19 ]; then
        remote_profile=INPUT_LOSS
        input_profiles=random3,random8,burst
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 19 ]; then
            remote_profile=INPUT_CONGESTION
            input_profiles=jitter,bandwidth,bandwidth-jitter
        fi
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_${remote_profile}_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual input=viewer-xtest pixels=viewer-root samples=480 impairment_cycles=3 recovery=preserved-connection credential=preserved child=unchanged network=restored desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote input-to-visible partial-degradation recovery'
        require_exact_fixed_receipt \
            "FLUTTER_PEER_INPUT_DEGRADATION_OK profiles=$input_profiles cycles=3 hold_ms=20000 samples=480 recovery_limit_ms=2500 deadline_ms=1000 p95_drift_ms=250 p99_drift_ms=250 stable_connection=true resources=bounded input=viewer-xtest pixels=viewer-root" \
            'installed Remote timed input and actual pixel recovery'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_NETWORK_RETIRED=pass profiles=6 actor_wrong_role=refused observer=exact-child loopback=restored ingress=removed interface=removed socket=removed' \
            'installed Remote network controller retirement'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 17 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_INPUT_RECOVERY_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual input=viewer-xtest pixels=viewer-root samples=480 pending_inputs=3 recovery=preserved-connection credential=preserved child=unchanged network=restored desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote input-to-visible outage recovery'
        require_exact_fixed_receipt \
            'FLUTTER_PEER_INPUT_RECOVERY_OK cycles=3 holds_ms=2000,6000,2000 samples=480 pending_inputs=3 recovery_limit_ms=2500 deadline_ms=1000 p95_drift_ms=250 p99_drift_ms=250 stable_connection=true resources=bounded input=viewer-xtest response=controlled-native-request pixels=viewer-root' \
            'installed Remote timed input and actual pixel recovery'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_NETWORK_RETIRED=pass profiles=6 actor_wrong_role=refused observer=exact-child loopback=restored ingress=removed interface=removed socket=removed' \
            'installed Remote network controller retirement'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 16 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_BACKOFF_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual pixels=fresh impairment_cycles=1 recovery=preserved-connection credential=preserved child=unchanged network=restored desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote long-outage recovery'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_NETWORK_RETIRED=pass profiles=2 actor_wrong_role=refused observer=exact-child loopback=restored ingress=removed interface=removed socket=removed' \
            'installed Remote network controller retirement'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 14 ] || [ "$FLUTTER_INSTALLED_SETTINGS" -eq 15 ]; then
        remote_profile=LOSS
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 15 ] || remote_profile=CONGESTION
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_${remote_profile}_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual pixels=fresh impairment_cycles=3 recovery=preserved-connection credential=preserved child=unchanged network=restored desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote partial network impairment and recovery'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_NETWORK_RETIRED=pass profiles=6 actor_wrong_role=refused observer=exact-child loopback=restored ingress=removed interface=removed socket=removed' \
            'installed Remote network controller retirement'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 13 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_NETWORK_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual pixels=fresh impairment_cycles=9 recovery=preserved-connection credential=preserved child=unchanged network=restored desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote network impairment and recovery'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_NETWORK_RETIRED=pass profiles=18 actor_wrong_role=refused observer=exact-child loopback=restored ingress=removed interface=removed socket=removed' \
            'installed Remote network controller retirement'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 12 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_REMOTE_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual viewer=actual pixels=fresh suspension_cycles=3 recovery=preserved-connection credential=preserved child=unchanged desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed Remote presentation and suspended-viewer recovery'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 11 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_CAMERA_BUSY_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual camera=vivid viewer=actual colors=2 busy=visible owner=preserved reacquisition=presented credential=preserved child=unchanged handles=retired desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed service busy-camera refusal and recovery'
        require_exact_fixed_receipt \
            "MEDIA_APPLICATION_FIXTURE=pass source=$FLUTTER_PEER_SOURCE_COMMIT kernel=6.1.0-50-amd64 native_node=2 viewers=1 generations=2 module=retired cleanup=joined" \
            'installed busy-camera kernel and device retirement'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 10 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_CAMERA_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked service=actual camera=vivid viewer=actual colors=5 interruption=recovered loss=visible reacquisition=presented credential=preserved child=unchanged handles=retired desktop=retired reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'installed service camera interruption, recovery and retirement'
        require_exact_fixed_receipt \
            "MEDIA_APPLICATION_FIXTURE=pass source=$FLUTTER_PEER_SOURCE_COMMIT kernel=6.1.0-50-amd64 native_node=2 viewers=1 generations=2 module=retired cleanup=joined" \
            'installed camera kernel and device retirement'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 9 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_CONFFILES_NATIVE=pass cases=3 app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 predecessor=conffile-only-fixture current=actual-package unmodified=removed modified=preserved deleted=absent abort=restored remove=preserved purge=retired neighbor=unchanged cleanup=joined" \
            'actual Debian obsolete conffile migration'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 8 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_UPGRADE_NATIVE=pass previous_app=$DEBIAN_UPGRADE_APP_COMMIT app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked upgrade=distinct-core-same-base service=actual old_processes=retired credential=preserved cpace=4 wrong_password=refused profile=unchanged reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'actual Debian package replacement across retained application revisions'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 7 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_INSTALL_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked install=dpkg reinstall=same-version service=actual credential=preserved remove=preserved purge=retired desktop=credential-bootstrap cpace=2 wrong_password=refused admin_units=4 cleanup=joined" \
            'dependency-complete Debian package lifecycle'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 6 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_CANDIDATE_NATIVE=pass app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 packages=2 equality=bytes constructor=production archive=validated payloads=unchanged install=unexecuted app_build=absent cleanup=joined" \
            'retained Linux application packaged by the production Debian constructor'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 5 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_CONCURRENT_STOP_NATIVE=pass cases=3 app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked install=dpkg replace=unpack-configure clients=actual-root-cli service=actual queued=2 shutdown=package-prerm barrier=ptrace stop_deadline=extended outcomes=Applied post_stop=refused restart=retained cpace=3 stale_refusals=1 reinstall=same-version remove=preserved purge=retired cleanup=joined" \
            'dependency-complete package replacement drains concurrent credential changes'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 4 ]; then
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_RECORDING_GRAPHICAL=pass cancellation=gtk-selection-and-password cancelled=2 fresh_authorizations=4 helpers=reaped protected=preserved profile=unchanged retry=same-gui-and-agent enabled=confirmed disabled=confirmed' \
            'installed recording cancellation and fresh graphical retry'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_RECORDING_CONCURRENT=pass guis=2 pending=one competing=explicit-refusal authorization=preserved retry=other-gui enabled=confirmed disabled=confirmed helpers=reaped credential=unchanged profile=unchanged' \
            'installed concurrent recording changes and retry from the refused GUI'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_RECORDING_REQUESTER_EXIT_RECOVERY=pass requester=SIGTERM phase=partial-password dialog=retired helpers=reaped protected=preserved profile=unchanged retry=surviving-gui-and-agent enabled=confirmed disabled=confirmed' \
            'installed recording requester exit retires pending authorization and permits fresh changes'
        require_exact_fixed_receipt \
            'LINUX_INSTALLED_RECORDING_STOP=pass unapproved=preserved admitted=persisted outcomes=truthful generations=3 helpers=reaped credential=unchanged profile=unchanged retry=same-gui-and-agent disabled=confirmed' \
            'installed recording shutdown preserves the authorization boundary and durable state'
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_SETTINGS_NATIVE=pass cases=5 app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked install=dpkg reinstall=same-version remove=preserved purge=retired ui=actual service=actual cancellation=gtk-selection-and-password authorization=polkit-pam helper=reaped protected=preserved profile=unchanged retry=same-gui-and-agent concurrent=gui-and-cli cpace=5 stale_refusals=1 cleanup=joined" \
            'dependency-complete packaged graphical cancellation and fresh authorized retry'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 3 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_ADMIN_FAILURE_NATIVE=pass cases=3 app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked install=dpkg reinstall=same-version remove=preserved purge=retired ui=actual service=actual denial=incorrect-admin-password authorization=polkit-pam helper=reaped protected=preserved profile=unchanged retry=same-gui-and-agent cpace=4 stale_refusals=1 cleanup=joined" \
            'dependency-complete packaged GUI incorrect administrator password and fresh authorized retry'
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -eq 2 ]; then
        require_exact_fixed_receipt \
            "LINUX_DEBIAN_SETTINGS_UNCERTAIN_NATIVE=pass cases=3 app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked install=dpkg reinstall=same-version remove=preserved purge=retired ui=actual service=actual authorization=polkit-pam child=kernel-stopped deadline=600 outcome=Uncertain durable=committed recovery=same-generation cpace=5 stale_refusals=2 restart=service cleanup=joined" \
            'dependency-complete packaged GUI uncertainty and retained credential recovery'
    else
    require_exact_fixed_receipt \
        'LINUX_INSTALLED_RECORDING_SETTINGS=pass enabled=confirmed disabled=confirmed authorization=polkit-pam denial=no-agent pending=disabled persistence=root-service restart=service-and-gui profile=unchanged credential=unchanged ui=actual' \
        'installed incoming recording preference workflow'
    require_exact_fixed_receipt \
        'LINUX_INSTALLED_SETTINGS_AGENT=pass lifetime=through-applied cleanup=joined' \
        'installed GUI authentication-agent retirement'
    require_exact_fixed_receipt \
        'LINUX_INSTALLED_SETTINGS_FAILURE=pass outcome=Failed service=absent protected=unchanged profile=unchanged recovery=same-gui-denied cleanup=joined' \
        'installed GUI unavailable-service failure and recovery'
    require_exact_fixed_receipt \
        "LINUX_DEBIAN_SETTINGS_FAILURE_NATIVE=pass cases=8 app_commit=$FLUTTER_APP_COMMIT manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 dependencies=apt-checked install=dpkg reinstall=same-version remove=preserved purge=retired ui=actual service=actual cancellation=before-submit denial=no-agent authorization=polkit-pam cpace=7 stale_refusals=3 restart=service-and-gui failure=service-unavailable cleanup=joined" \
        'dependency-complete packaged Flutter password failure and recovery'
    fi
    require_exact_fixed_receipt \
        "LINUX_INSTALLED_SETTINGS_VM=pass harness=$FLUTTER_PEER_SOURCE_COMMIT manifest=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 network=none root=disposable-guest-only app_build=absent cleanup=joined" \
        'installed Flutter password settings VM result'
    require_exact_fixed_receipt 'VERIFIER_VM_CLOUD_INIT=pass' 'installed settings cloud-init completion'
elif [ "$MODE" = flutter-peer-presentation ]; then
    peer_scenario=focus-reconnect-resource
    [ "$FLUTTER_SCREENSHOT_SAVE" -eq 0 ] || peer_scenario=screenshot-save
    [ "$FLUTTER_RECORDING_DIRECTORY" -ne 1 ] || peer_scenario=recording-directory
    [ "$FLUTTER_RECORDING_DIRECTORY" -ne 2 ] || peer_scenario=incoming-recording
    [ "$FLUTTER_VIEW_SCALING" -eq 0 ] || peer_scenario=view-scaling
    [ "$FLUTTER_IMAGE_QUALITY" -eq 0 ] || peer_scenario=image-quality
    [ "$FLUTTER_QUALITY_RESTART" -eq 0 ] || peer_scenario=quality-restart
    [ "$FLUTTER_IMAGE_QUALITY_SAVE_FAILURE" -eq 0 ] || peer_scenario=image-quality-save-failure
    [ "$FLUTTER_AUDIO_MUTE" -eq 0 ] || peer_scenario=audio-mute
    [ "$FLUTTER_SESSION_CLOSE" -ne 1 ] || peer_scenario=session-close
    [ "$FLUTTER_MONITOR_SWITCH" -ne 1 ] || peer_scenario=monitor-switch
    [ "$FLUTTER_RECENT_SEARCH" -eq 0 ] || peer_scenario=recent-search
    [ "$FLUTTER_ACCOUNT_STORES" -eq 0 ] || peer_scenario=account-stores
    [ "$FLUTTER_NATIVE_COMPONENTS" -eq 0 ] || peer_scenario=native-components
    [ "$FLUTTER_MONITOR_SWITCH" -ne 2 ] || peer_scenario=monitor-burst
    [ "$FLUTTER_SESSION_CLOSE" -ne 3 ] || peer_scenario=wake-lock
    [ "$FLUTTER_SESSION_CLOSE" -ne 2 ] || peer_scenario=background-close
    [ "$FLUTTER_THEME_RESTART" -eq 0 ] || peer_scenario=theme-restart
    [ "$FLUTTER_LANGUAGE_RESTART" -ne 1 ] || peer_scenario=language-restart
    [ "$FLUTTER_LANGUAGE_RESTART" -ne 2 ] || peer_scenario=language-direction
    [ "$FLUTTER_THEME_APPEARANCE" -eq 0 ] || peer_scenario=theme-appearance
    [ "$FLUTTER_THEME_SAVE_FAILURE" -eq 0 ] || peer_scenario=theme-save-failure
    [ "$FLUTTER_VIEWER_ISOLATION" -eq 0 ] || peer_scenario=viewer-isolation
    [ "$FLUTTER_CAMERA_UNAVAILABLE" -eq 0 ] || peer_scenario=camera-unavailable
    if [ "$FLUTTER_CAMERA_SHARED" -eq 1 ]; then
        peer_scenario=camera-shared
        require_exact_fixed_receipt \
            "MEDIA_APPLICATION_FIXTURE=pass source=$FLUTTER_PEER_SOURCE_COMMIT kernel=6.1.0-50-amd64 native_node=2 viewers=2 generations=3 module=retired cleanup=joined" \
            'native camera application lifecycle'
    fi
    if [ "$FLUTTER_CAMERA_BUSY" -eq 1 ]; then
        peer_scenario=camera-busy
        require_exact_fixed_receipt \
            "MEDIA_APPLICATION_FIXTURE=pass source=$FLUTTER_PEER_SOURCE_COMMIT kernel=6.1.0-50-amd64 native_node=2 viewers=1 generations=2 module=retired cleanup=joined" \
            'busy camera application lifecycle'
    fi
    [ "$FLUTTER_VIEWER_SOAK" -eq 0 ] || peer_scenario=viewer-soak
    [ "$FLUTTER_INPUT_LATENCY" -eq 0 ] || peer_scenario=input-latency
    [ "$FLUTTER_INPUT_SOAK" -eq 0 ] || peer_scenario=input-soak
    case "$FLUTTER_CREDENTIAL_RESTART" in
        1) peer_scenario=credential-restart ;;
        2) peer_scenario=credential-rotation ;;
        3) peer_scenario=credential-forget ;;
        4) peer_scenario=credential-menu ;;
        5) peer_scenario=credential-menu-accessible ;;
        6) peer_scenario=credential-retry ;;
    esac
    [ "$FLUTTER_VIEWER_SUSPEND" -eq 0 ] || peer_scenario=viewer-suspend
    [ "$FLUTTER_CLIPBOARD_TEXT" -ne 1 ] || peer_scenario=clipboard-text
    [ "$FLUTTER_CLIPBOARD_TEXT" -ne 2 ] || peer_scenario=clipboard-images
    case "$FLUTTER_MOUSE_INPUT" in
        1) peer_scenario=mouse-input ;;
        2) peer_scenario=mouse-retirement ;;
    esac
    case "$FLUTTER_KEYBOARD_INPUT" in
        1) peer_scenario=keyboard-input ;;
        2) peer_scenario=keyboard-retirement ;;
        3) peer_scenario=keyboard-modes ;;
        6) peer_scenario=keyboard-restart ;;
        7) peer_scenario=keyboard-save-failure ;;
        8) peer_scenario=keyboard-translate ;;
        9) peer_scenario=keyboard-repeat ;;
        4) peer_scenario=view-only ;;
        5) peer_scenario=view-only-save-failure ;;
    esac
    case "$FLUTTER_NETWORK_IMPAIRMENT" in
        1) peer_scenario=network-impairment ;;
        2) peer_scenario=network-loss ;;
        3) peer_scenario=network-congestion ;;
        4) peer_scenario=input-recovery ;;
        5) peer_scenario=input-loss ;;
        6) peer_scenario=input-congestion ;;
        7) peer_scenario=congestion-soak ;;
        8) peer_scenario=input-congestion-soak ;;
    esac
    require_exact_fixed_receipt \
        "FLUTTER_PEER_PRESENTATION_SMOKE_OK commit=$FLUTTER_PEER_SOURCE_COMMIT tree=$FLUTTER_PEER_SOURCE_TREE archive_sha256=$FLUTTER_PEER_SOURCE_ARCHIVE_SHA256 flutter=$FLUTTER_PEER_FLUTTER_VERSION tools=$FLUTTER_PEER_TOOLS_MODE scope=linux-x11-full-peer-$peer_scenario network=owned-none-namespace app_commit=$FLUTTER_APP_COMMIT app_tree=$FLUTTER_APP_TREE manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 build=absent" \
        'focused Flutter full-peer product verdict'
    require_exact_fixed_receipt \
        "LINUX_FLUTTER_APP_REPLAY_VM=pass harness_commit=$FLUTTER_PEER_SOURCE_COMMIT harness_tree=$FLUTTER_PEER_SOURCE_TREE archive=$FLUTTER_PEER_SOURCE_ARCHIVE_SHA256 app_commit=$FLUTTER_APP_COMMIT app_tree=$FLUTTER_APP_TREE manifest_sha256=$FLUTTER_APP_EXPECTED_MANIFEST_SHA256 driver_runtime=$DEV_CHECK_IMAGE_CONFIG_ID uid=1000 gid=1000 root=refused foreign=refused caller=refused vm_network=none container_network=owned-none-namespace artifact=readonly-landlocked build=absent cleanup=joined" \
        'focused Flutter full-peer VM verdict'
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused Flutter full-peer cloud-init completion marker'
elif [ "$MODE" = dart-audit ]; then
    require_exact_fixed_receipt \
        'VERIFY-DART-AUDIT: green — exact OSV status, telemetry, and structured results contain no unignored advisories against the pinned current Pub snapshot (R-R3/R-S11be)' \
        'focused Dart advisory verdict'
    mapfile -t dart_audit_receipts < <(
        /usr/bin/grep -Eo \
            "DART_AUDIT_VM=pass commit=$DART_SOURCE_COMMIT tree=$DART_SOURCE_TREE image=$DART_AUDIT_IMAGE_ID runtime=$DART_AUDIT_IMAGE_CONFIG_ID lock=[0-9a-f]{64} policy=[0-9a-f]{64} uid=4000 gid=4000 nofile=524544 vm_network=none container_network=none root=refused foreign=refused source=readonly cleanup=joined" \
            "$SERIAL_LOG" || true
    )
    [ "${#dart_audit_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'focused Dart-audit receipt is absent or duplicated'; }
    printf '%s\n' "${dart_audit_receipts[0]}"
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused Dart-audit cloud-init completion marker'
elif [ "$MODE" = rust-audit ]; then
    require_exact_fixed_receipt \
        'VERIFY-AUDIT: green — immutable-image cargo-audit and cargo-deny completed offline against one current pinned RustSec snapshot with exact reasoned accepts (R-R3/R-S11bf)' \
        'focused Rust advisory verdict'
    mapfile -t rust_audit_receipts < <(
        /usr/bin/grep -Eo \
            "RUST_AUDIT_VM=pass commit=$RUST_AUDIT_SOURCE_COMMIT tree=$RUST_AUDIT_SOURCE_TREE image=$RUST_AUDIT_IMAGE_ID runtime=$RUST_AUDIT_IMAGE_CONFIG_ID lock=[0-9a-f]{64} policy=[0-9a-f]{64} vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 uid=1000 gid=1000 nofile=524544 vm_network=none container_network=none root=refused foreign=refused source=readonly vendor_input=readonly-landlocked scanner_root=readonly caps=none nnp=on cleanup=joined" \
            "$SERIAL_LOG" || true
    )
    [ "${#rust_audit_receipts[@]}" -eq 1 ] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'focused Rust-audit receipt is absent or duplicated'; }
    printf '%s\n' "${rust_audit_receipts[0]}"
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused Rust-audit cloud-init completion marker'
else
    require_exact_fixed_receipt \
        "FLUTTER_TOOLS_OFFLINE_FRESHNESS=pass version=$FLUTTER_PRESENTATION_CANDIDATE_VERSION lock=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_TOOLS_LOCK implicit_pub=prevented" \
        'focused Flutter-tools offline freshness receipt'
    require_exact_fixed_receipt \
        'FLUTTER_TEST_RESULT_PARSER=pass tests=4' \
        'Flutter result parser regression receipt'
    if [ "$FLUTTER_TEST_PROFILE" = frame-queue ]; then
        queue_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/models/latest_frame_queue.dart" | /usr/bin/awk '{print $1}')"
        queue_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/latest_frame_queue_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_FRAME_QUEUE_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=26 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION queue=$queue_sha256 tests_source=$queue_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-queue-tests cleanup=joined" \
            'focused Flutter frame-queue receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = direct-address ]; then
        address_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/common/formatter/direct_address.dart" | /usr/bin/awk '{print $1}')"
        port_formatter_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/common/formatter/port_number.dart" | /usr/bin/awk '{print $1}')"
        rdp_field_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/common/widgets/rdp_port_field.dart" | /usr/bin/awk '{print $1}')"
        address_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/address_validator_test.dart" | /usr/bin/awk '{print $1}')"
        address_vectors_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/fixtures/direct_address.json" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_DIRECT_ADDRESS_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=45 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION validator=$address_sha256 port_formatter=$port_formatter_sha256 rdp_field=$rdp_field_sha256 tests_source=$address_tests_sha256 vectors=$address_vectors_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-address-tests cleanup=joined" \
            'focused Flutter direct-address receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = file-metadata ]; then
        require_exact_fixed_receipt \
            "FLUTTER_FILE_METADATA_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=16 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION bridge=absent source=readonly network=none cleanup=joined" \
            'file timestamp formatting and raw metadata ordering'
    elif [ "$FLUTTER_TEST_PROFILE" = keyboard-layout ]; then
        require_exact_fixed_receipt \
            "FLUTTER_KEYBOARD_LAYOUT_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=7 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION bridge=absent source=readonly network=none cleanup=joined" \
            'rendered keyboard layout choices'
    elif [ "$FLUTTER_TEST_PROFILE" = help-button ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/desktop/widgets/button.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test_probes/fixed_width_button_layout_cases.dart.inc" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_HELP_BUTTON_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=14 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-help-button-tests cleanup=joined" \
            'focused Flutter help-button receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = menu-button ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/desktop/widgets/menu_button.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/menu_button_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_MENU_BUTTON_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=6 tests=61 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-menu-button-tests cleanup=joined" \
            'focused Flutter menu-button receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = draggable-divider ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/desktop/widgets/dragable_divider.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/draggable_divider_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_DRAGGABLE_DIVIDER_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=22 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-draggable-divider-tests cleanup=joined" \
            'focused Flutter draggable-divider receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = hold-drag ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/common/widgets/gestures.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/hold_tap_move_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_HOLD_DRAG_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=17 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-hold-drag-tests cleanup=joined" \
            'focused Flutter hold-drag receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = locales ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/common/locales.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/locales_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_LOCALE_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=16 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-locale-tests cleanup=joined" \
            'focused Flutter locale receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = path-labels ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/common/widgets/start_ellipsis_text.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/start_ellipsis_text_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_PATH_LABEL_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=16 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-path-label-tests cleanup=joined" \
            'focused Flutter path-label receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = setting-checkbox ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/common/widgets/setting_checkbox.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/setting_checkbox_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_SETTING_CHECKBOX_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=8 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-setting-checkbox-tests cleanup=joined" \
            'focused Flutter setting-checkbox receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = list-search ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/desktop/widgets/list_search_action_listener.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/list_search_action_listener_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_LIST_SEARCH_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=11 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-list-search-tests cleanup=joined" \
            'focused Flutter list-search receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = credential-badge ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/common/widgets/peer_credential_badge.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/peer_credential_badge_accessibility_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_CREDENTIAL_BADGE_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=14 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-credential-badge-tests cleanup=joined" \
            'focused Flutter credential-badge receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = peer-search ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/common/widgets/peer_tab_page.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test_probes/peer_search_cases.dart.inc" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_PEER_SEARCH_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=36 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=peer-page-construction-and-rendered-search-tests cleanup=joined" \
            'focused Flutter peer-search receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = tab-selection ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/desktop/widgets/tabbar_widget.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test_probes/tab_selection_cases.dart.inc" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_TAB_SELECTION_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=31 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-tab-selection-tests cleanup=joined" \
            'focused Flutter tab-selection receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = connection-page ]; then
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/desktop/pages/connection_page.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test_probes/connection_page_cases.dart.inc" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_CONNECTION_PAGE_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=18 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$widget_sha256 tests_source=$widget_tests_sha256 source=readonly network=none cleanup=joined" \
            'desktop and mobile connection-page receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = status-refresh ]; then
        lifecycle_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/models/server_status_refresh_loop.dart" | /usr/bin/awk '{print $1}')"
        lifecycle_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/server_status_refresh_loop_test.dart" | /usr/bin/awk '{print $1}')"
        widget_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/desktop/pages/connection_page.dart" | /usr/bin/awk '{print $1}')"
        widget_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test_probes/listener_status_cases.dart.inc" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_STATUS_REFRESH_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=23 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION lifecycle=$lifecycle_sha256 tests_source=$lifecycle_tests_sha256 widget=$widget_sha256 widget_tests=$widget_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-status-refresh-tests cleanup=joined" \
            'focused Flutter status-refresh receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = share-rdp ]; then
        lifecycle_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/models/share_rdp_change_lifecycle.dart" | /usr/bin/awk '{print $1}')"
        lifecycle_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/share_rdp_change_lifecycle_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_SHARE_RDP_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=4 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION lifecycle=$lifecycle_sha256 tests_source=$lifecycle_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-rdp-sharing-lifecycle-tests cleanup=joined" \
            'focused Flutter RDP-sharing lifecycle receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = password-fields ]; then
        password_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/common/widgets/password_text_field.dart" | /usr/bin/awk '{print $1}')"
        password_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/password_text_field_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_PASSWORD_FIELD_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=3 tests=25 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION widget=$password_sha256 tests_source=$password_tests_sha256 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-password-field-tests cleanup=joined" \
            'focused Flutter password-field receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
        for native_receipt in \
            'LINUX_WINDOW_CHANNEL_BEFORE=observed cases=8 failed=8' \
            'LINUX_WINDOW_CHANNEL_CURRENT=pass cases=8' \
            'LINUX_WINDOW_VALUE_OWNERSHIP=pass observer=asan-free-stack paths=3 maps=135 values=405 before_retired=0 current_retired=405 controls=2' \
            'LINUX_WINDOW_CHANNEL_SCOPE=component codec=flutter-3.24.5 messenger=controlled windows=unexecuted'; do
            require_exact_fixed_receipt "$native_receipt" 'native window-channel result'
        done
        native_artifact_line="$(/usr/bin/grep -Eo 'LINUX_WINDOW_CHANNEL_ARTIFACTS=pass before=[0-9a-f]{64} current=[0-9a-f]{64} flutter=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")"
        [[ "$native_artifact_line" =~ ^LINUX_WINDOW_CHANNEL_ARTIFACTS=pass\ before=[0-9a-f]{64}\ current=[0-9a-f]{64}\ flutter=[0-9a-f]{64}\ unchanged=before-after$ ]] \
            || fail 'native window-channel artifact receipt differs'
        require_exact_fixed_receipt \
            "FLUTTER_WINDOW_DISPATCH_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=8 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-and-linux-native-channel-tests cleanup=joined" \
            'focused Flutter window-dispatch receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = modifier-release ]; then
        require_exact_fixed_receipt \
            "FLUTTER_MODIFIER_RELEASE_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=5 tests=126 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-modifier-release-tests cleanup=joined" \
            'focused Flutter modifier release receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
        require_exact_fixed_receipt \
            "FLUTTER_COMBO_BOX_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=12 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-combo-box-tests cleanup=joined" \
            'focused Flutter combo-box receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
        require_exact_fixed_receipt \
            "FLUTTER_IMAGE_QUALITY_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=33 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-image-quality-tests cleanup=joined" \
            'focused Flutter image-quality receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = auto-disconnect ]; then
        require_exact_fixed_receipt \
            "FLUTTER_AUTO_DISCONNECT_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=13 tests=348 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-auto-disconnect-tests cleanup=joined" \
            'focused Flutter auto-disconnect timeout receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = directory-ordering ]; then
        require_exact_fixed_receipt \
            "FLUTTER_DIRECTORY_ORDERING_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=10 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-directory-ordering-tests cleanup=joined" \
            'focused Flutter directory ordering receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
        [ "$(/usr/bin/grep -Ec 'FLUTTER_FILE_NAVIGATION_GENERATED=pass mode=filtered-freezed seconds=[0-9]+ rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} dart_sha256=[0-9a-f]{64} freezed_sha256=[0-9a-f]{64}' "$SERIAL_LOG")" -eq 1 ] \
            && [ "$(/usr/bin/grep -Fc 'FLUTTER_FILE_NAVIGATION_GENERATED=' "$SERIAL_LOG")" -eq 1 ] \
            && [ "$(/usr/bin/grep -Ec 'FLUTTER_FILE_NAVIGATION_BRIDGE_USE=pass dart_sha256=[0-9a-f]{64} freezed_sha256=[0-9a-f]{64} unchanged=before-after' "$SERIAL_LOG")" -eq 1 ] \
            && [ "$(/usr/bin/grep -Fc 'FLUTTER_FILE_NAVIGATION_BRIDGE_USE=' "$SERIAL_LOG")" -eq 1 ] \
            || fail 'file-navigation exact generated API binding differs'
        require_exact_fixed_receipt \
            "FLUTTER_FILE_NAVIGATION_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=8 tests=132 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-file-navigation-tests cleanup=joined" \
            'focused Flutter file navigation receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = peer-data ]; then
        require_exact_fixed_receipt \
            "FLUTTER_PEER_DATA_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=7 tests=113 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-peer-decode-tests cleanup=joined" \
            'focused Flutter peer decode receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = file-columns ]; then
        require_exact_fixed_receipt \
            "FLUTTER_FILE_COLUMNS_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=13 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-file-columns-tests cleanup=joined" \
            'focused Flutter file columns receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = file-search ]; then
        require_exact_fixed_receipt \
            "FLUTTER_FILE_SEARCH_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=12 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-file-search-tests cleanup=joined" \
            'focused Flutter file search receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = screenshot-save ]; then
        require_exact_fixed_receipt \
            "FLUTTER_SCREENSHOT_SAVE_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=12 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-screenshot-save-tests cleanup=joined" \
            'focused Flutter screenshot save receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes ]; then
        require_exact_fixed_receipt \
            "FLUTTER_CLIPBOARD_KEYSTROKES_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=12 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-clipboard-keystrokes-tests cleanup=joined" \
            'focused Flutter clipboard keystrokes receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons ]; then
        require_exact_fixed_receipt \
            "FLUTTER_VIRTUAL_MOUSE_BUTTONS_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=17 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-virtual-mouse-buttons-tests cleanup=joined" \
            'focused Flutter virtual mouse buttons receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = virtual-joystick ]; then
        require_exact_fixed_receipt \
            "FLUTTER_VIRTUAL_JOYSTICK_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=8 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-virtual-joystick-tests cleanup=joined" \
            'focused Flutter virtual joystick receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = floating-position ]; then
        require_exact_fixed_receipt \
            "FLUTTER_FLOATING_POSITION_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=23 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-floating-position-tests cleanup=joined" \
            'focused Flutter floating position receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = restart-dialog ]; then
        require_exact_fixed_receipt \
            "FLUTTER_RESTART_DIALOG_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=9 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-restart-dialog-tests cleanup=joined" \
            'focused Flutter restart dialog receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = custom-scale ]; then
        require_exact_fixed_receipt \
            "FLUTTER_CUSTOM_SCALE_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=49 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-custom-scale-tests cleanup=joined" \
            'focused Flutter custom scale receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = trackpad-speed ]; then
        require_exact_fixed_receipt \
            "FLUTTER_TRACKPAD_SPEED_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=16 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-trackpad-speed-tests cleanup=joined" \
            'focused Flutter trackpad speed receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
        require_exact_fixed_receipt \
            "FLUTTER_AUDIO_INPUT_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=4 tests=49 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-audio-input-tests cleanup=joined" \
            'focused Flutter audio input receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = reconnect ]; then
        require_exact_fixed_receipt \
            "FLUTTER_RECONNECT_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=15 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-reconnect-tests cleanup=joined" \
            'focused Flutter reconnect receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
        require_exact_fixed_receipt \
            "FLUTTER_FILE_PROGRESS_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=52 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-file-progress-tests cleanup=joined" \
            'focused Flutter file progress receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = connect-password ]; then
        require_exact_fixed_receipt \
            "FLUTTER_CONNECT_PASSWORD_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=14 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-connect-password-tests cleanup=joined" \
            'focused Flutter connect password receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
        require_exact_fixed_receipt \
            'verify-linux-service-password-ipc: source checks passed' \
            'supplementary password IPC source checks'
        require_exact_fixed_receipt \
            'FLUTTER_PEER_METADATA_BRIDGE=pass retired_loader=absent dart=fresh rust=fresh' \
            'fresh peer-metadata bridge absence receipt'
        require_exact_fixed_receipt \
            'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' \
            'fresh direct-password generated API absence'
        require_exact_fixed_receipt \
            "FLUTTER_CREDENTIAL_DIALOG_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=10 tests=120 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-credential-dialog-tests cleanup=joined" \
            'focused Flutter credential-dialog receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = cm-duration ]; then
        require_exact_fixed_receipt \
            "FLUTTER_CM_DURATION_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=9 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-cm-duration-native-doubles cleanup=joined" \
            'focused Flutter CM duration receipt'
    elif [[ "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme ]]; then
        require_exact_fixed_receipt \
            "FLUTTER_SETTINGS_NAVIGATION_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=1 tests=$FLUTTER_SETTINGS_TEST_COUNT flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-settings-native-doubles cleanup=joined" \
            'focused Flutter settings navigation receipt'
    elif [ "$FLUTTER_TEST_PROFILE" = terminal-output ]; then
        decoder_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/lib/models/terminal_output_decoder.dart" | /usr/bin/awk '{print $1}')"
        decoder_tests_sha256="$(/usr/bin/sha256sum "$REPO_ROOT/flutter/test/terminal_output_decoder_test.dart" | /usr/bin/awk '{print $1}')"
        require_exact_fixed_receipt \
            "FLUTTER_TERMINAL_OUTPUT_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=2 tests=37 flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION decoder=$decoder_sha256 tests_source=$decoder_tests_sha256 frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-terminal-tests cleanup=joined" \
            'focused Flutter terminal output/lifetime receipt'
    else
        require_exact_fixed_receipt \
            "FLUTTER_MODEL_TESTS_VM=pass commit=$FLUTTER_SOURCE_COMMIT tree=$FLUTTER_SOURCE_TREE suites=30 tests=$FLUTTER_MODEL_TEST_COUNT flutter=$FLUTTER_PRESENTATION_CANDIDATE_VERSION rust=1.75.0 llvm=$LLVM_VERSION frb=$SHA256_FLUTTER_PEER_FRB_CODEGEN cargo_vendor=$SHA256_CARGO_VENDOR_CLOSURE_V1 pub_cache=$SHA256_FLUTTER_PRESENTATION_CANDIDATE_PUB_CACHE builder_index=$DEB_BUILDER_IMAGE_ID builder_runtime=$DEB_BUILDER_CONFIG_ID uid=1000 gid=1000 vm_network=none container_network=none root=readonly caps=none nnp=on apparmor=docker-default evidence=generated-bridge-model-tests cleanup=joined" \
            'focused Flutter model-test receipt'
    fi
    require_exact_fixed_receipt \
        'VERIFIER_VM_CLOUD_INIT=pass' \
        'focused Flutter-test cloud-init completion marker'
fi
[ "$MODE" != debian-systemd-lifecycle ] || /usr/bin/grep -Fq \
    'VERIFIER_VM_CLOUD_INIT=pass' "$SERIAL_LOG" \
    || { tail -n 240 "$SERIAL_LOG" >&2; fail 'lifecycle cloud-init completion marker is absent'; }
[ "$(/usr/bin/sha512sum "$BASE")" = "$base_before" ] \
    || fail 'read-only Debian base changed'
if [ "$BASE_READONLY_TEST" -eq 1 ]; then
    [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$INPUT_ROOT/$IMAGE_NAME"):$(/usr/bin/sha512sum "$INPUT_ROOT/$IMAGE_NAME")" = "$canonical_base_before" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'read-only base test changed canonical input or admitted source'
fi
[ "$(/usr/bin/sha256sum "$BASE_METADATA_SOURCE")" = "$base_metadata_source_before" ] \
    || fail 'Debian verifier-VM base admission source changed'
[ "$(/usr/bin/sha256sum "$DOCKER_BUNDLE")" = "$docker_before" ] \
    || fail 'read-only Docker bundle changed'
[ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$GIT_PACKAGE"):$(/usr/bin/sha256sum "$GIT_PACKAGE")" = \
  "$git_package_before" ] \
    || fail 'read-only Git package changed'
[ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$BOOT_ROOT")" = "$boot_root_before" ] \
    || fail 'direct-boot cache directory changed during execution'
[ "$(/usr/bin/find "$BOOT_ROOT" -mindepth 1 -maxdepth 1 -printf x)" = xx ] \
    || fail 'direct-boot cache inventory changed during execution'
[ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$KERNEL"):$(/usr/bin/sha256sum "$KERNEL")" = "$kernel_before" ] \
    || fail 'direct-boot kernel changed during execution'
[ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$INITRD"):$(/usr/bin/sha256sum "$INITRD")" = "$initrd_before" ] \
    || fail 'direct-boot initramfs changed during execution'
[ "$(/usr/bin/sha256sum "$OUTER_SOURCE" "$GUEST_SCRIPT" "$ENTRY_PREFLIGHT" "$VERIFY_SCRIPT" "$VERIFY_RELEASE_SOURCE" "$RELEASE_PARENT_SOURCE" "$RELEASE_PUBLISHER_SOURCE" "$RELEASE_FINALIZER_SOURCE" "$RELEASE_WORKSPACE_RUNTIME_TEST" "$RUN_ADMISSION_TEST" "$ANDROID_PEER_ARTIFACT_SOURCE" "$ANDROID_PEER_ARTIFACT_TEST" "$ANDROID_RUNTIME_PROGRESS_TEST" "$FORK_VERSION_SOURCE" "$APPLE_CHECK_SOURCE" "$FLUTTER_PEER_SOURCE" "$FLUTTER_TOOLS_FINALIZER_SOURCE" "$VERIFY_SCAN_SOURCE" "$FRB_CODEGEN_SOURCE" "$DART_VERIFY_SOURCE" "$SMOKE_SERVER_SOURCE" "${AUTHORITY_GATE_SOURCES[@]}" "$RUST_AUDIT_SOURCE" "$RUST_AUDIT_POLICY_SOURCE" "$RUST_AUDIT_CHECKER" "$RUST_AUDIT_DOCKERFILE_SOURCE" "$ANDROID_KEYSTORE_SOURCE" "$ANDROID_KEYSTORE_INNER" "$ANDROID_KEYSTORE_CHECKER" "$ANDROID_BUILDER_SOURCE" "$ANDROID_APK_BUILD_SOURCE" "$ANDROID_BUILDER_CHECKER" "$ANDROID_GRADLE_SOURCE" "$ANDROID_GRADLE_CHECKER" "$ANDROID_BUILDER_IMAGE_CHECKER" "$DEB_BUILDER_IMAGE_CHECKER" "$DEBIAN_BUILDER_SOURCE" "$DEBIAN_BUILDER_AUTHORITY_CHECKER" "$SYSTEMD_RUNTIME_LIBS_SOURCE" "$SYSTEMD_LIFECYCLE_GUEST_SOURCE" "$SYSTEMD_LOGINCTL_SOURCE" "$DEBIAN_PACKAGE_AUTHORITY_SOURCE" "$SYSTEMD_UNIT_SOURCE" "$DEV_CHECK_DOCKERFILE_SOURCE" "$WIN_HELPER_IMAGE_CHECKER" "$WINDOWS_HELPER_AUTHORITY_CHECKER" "$WINDOWS_HELPER_RUNTIME_TEST" "$ANDROID_BUILDER_DOCKERFILE" "$DEB_BUILDER_DOCKERFILE" "$WIN_HELPER_DOCKERFILE" "$BUILDER_BOOTSTRAP_SEAL_DOCKERFILE" "$ANDROID_BUILDER_CERTIFICATION_DOCKERFILE" "$DEB_BUILDER_CERTIFICATION_DOCKERFILE" "$WIN_HELPER_CERTIFICATION_DOCKERFILE" "$WINDOWS_HELPER_RUNTIME_SOURCE" "$WINDOWS_HELPER_EXTRACTOR" "$WINDOWS_GOLDEN_INSPECTOR" "$WINDOWS_BUILD_SOURCE" "$WINDOWS_PROVISION_SOURCE" "$WINDOWS_GOLDEN_SOURCE" "$ANDROID_RUST_SOURCE" "$ANDROID_EMULATOR_BOOT_SOURCE" "$ANDROID_EMULATOR_APP_SOURCE" "$ANDROID_EMULATOR_RUNTIME_SOURCE" "$ANDROID_RECENTS_DRIVER_SOURCE" "$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES" "$ANDROID_EMULATOR_APK_VERIFIER" "$ANDROID_APK_MANIFEST_VERIFIER" "$ARTIFACT_RESULT_PUBLISHER_SOURCE" "$OFFLINE_IMAGE_PROVENANCE_SOURCE" "$ONLINE_FETCH_SOURCE" "$ONLINE_FETCH_VM_SOURCE" "$ONLINE_FETCH_VM_GUEST_SOURCE" "$ONLINE_FETCH_ENTRY_PREFLIGHT" "$ONLINE_FETCH_AUTHORITY_CHECKER" "$ONLINE_FETCH_RENAME_CHECKER" "$ONLINE_PUB_CACHE_OUTPUT_SOURCE" "$ONLINE_GRADLE_OUTPUT_SOURCE" "$ONLINE_GRADLE_OUTPUT_AUTHORITY_CHECKER" "$ANDROID_GRADLE_CACHE_PROJECTOR" "$ANDROID_GRADLE_WRAPPER_PROPERTIES" "$DART_AUDIT_SOURCE" "$DART_AUDIT_RESULT_SOURCE" "$DART_AUDIT_CHECKER" "$REQUIREMENTS_SOURCE" "$HARDENING_SOURCE" "$BOOT_DERIVER" "$CAPTURE_HELPER" "$CLEANUP_HELPER" "$VM_STORAGE_SOURCE" "$SCRIPT_DIR/vm-transient-storage.sh" "$VIRTIOFSD_LAUNCHER" "$LIB_SOURCE" "$PIN_SOURCE")" = "$sources_before" ] \
    || fail 'verifier-VM harness source changed during execution'
if [[ "$MODE" = linux-service-uid-tests || "$MODE" = linux-systemd-notification-tests || "$MODE" = linux-ipc-parent-tests ]]; then
    focused_inputs_after="$(linux_service_uid_input_inventory)" \
        || fail 'cannot inventory sealed Linux UID-policy input postconditions'
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Linux UID-policy inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$RUST_TEST_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$RUST_TEST_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$RUST_TEST_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Linux UID-policy source archive changed during execution'
elif [ "$MODE" = hbb-common-fs ] || [ "$MODE" = cpace-recovery-tests ] \
   || [ "$MODE" = linux-pa-authority-tests ]; then
    focused_inputs_after="$(
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS" "$CARGO_VENDOR_ROOT"
        if [ "$HBB_LOGIND_NATIVE" -eq 1 ]; then
            /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
                "$CARGO_VENDOR_CONFIG" "$DEV_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
            /usr/bin/sha256sum -- \
                "$CARGO_VENDOR_CONFIG" "$DEV_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
        elif [ "$MODE" = linux-pa-authority-tests ]; then
            /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
                "$CARGO_VENDOR_CONFIG" "$DEV_CHECK_IMAGE_ARCHIVE" \
                "$PA_RUNTIME_CANDIDATE" "$VIRTIOFSD_PACKAGE"
            /usr/bin/sha256sum -- \
                "$CARGO_VENDOR_CONFIG" "$DEV_CHECK_IMAGE_ARCHIVE" \
                "$PA_RUNTIME_CANDIDATE" "$VIRTIOFSD_PACKAGE"
        else
            /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
                "$RUST_TEST_ARCHIVE" "$CARGO_VENDOR_CONFIG" "$DEB_BUILDER_ARCHIVE" \
                "$VIRTIOFSD_PACKAGE"
            /usr/bin/sha256sum -- "$RUST_TEST_ARCHIVE" "$CARGO_VENDOR_CONFIG" \
                "$DEB_BUILDER_ARCHIVE" "$VIRTIOFSD_PACKAGE"
        fi
    )"
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed focused-test inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$RUST_TEST_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$RUST_TEST_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$RUST_TEST_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Rust-test source archive changed during execution'
    if [ "$HBB_FUSE_READ_TESTS" -eq 1 ]; then
        [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$FUSE_BEFORE_SOURCE")" = \
          "$HOST_UID:$HOST_GID:400:1" ] \
            || fail 'earlier FUSE source ownership changed during execution'
        verify_sha256 "$FUSE_BEFORE_SOURCE" 3c7fad9d747cec3489ca6d4f09f41a81c59d1ae66d72b20c9f122d1c7cff6154
    fi
elif [ "$MODE" = apple-conform ]; then
    focused_inputs_after="$(
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS" "$CARGO_VENDOR_ROOT"
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
            "$CARGO_VENDOR_CONFIG" "$APPLE_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
        /usr/bin/sha256sum -- \
            "$CARGO_VENDOR_CONFIG" "$APPLE_CHECK_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
    )"
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Apple-conformance inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$APPLE_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$APPLE_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$APPLE_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Apple-conformance source archive changed during execution'
elif [ "$MODE" = android-rust-lifecycle-tests ]; then
    focused_inputs_after="$(
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- \
            "${rust_lifecycle_dirs[@]}"
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
            "${rust_lifecycle_files[@]}"
        /usr/bin/sha256sum -- "${rust_lifecycle_files[@]}"
        if [[ "$RUST_TEST_PROFILE" = whiteboard-display-lifetime || "$RUST_TEST_PROFILE" = whiteboard-helper-lifetime || "$RUST_TEST_PROFILE" = input-revocation || "$RUST_TEST_PROFILE" = input-release || "$RUST_TEST_PROFILE" = input-lifetime || "$RUST_TEST_PROFILE" = clipboard || "$RUST_TEST_PROFILE" = video-vpx ]]; then
            engine_xvfb_input_inventory
        fi
    )"
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Android Rust-lifecycle inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$RUST_TEST_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$RUST_TEST_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$RUST_TEST_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Android Rust-lifecycle source archive changed during execution'
elif [ "$MODE" = android-rust-target-check ]; then
    focused_inputs_after="$(android_rust_target_input_inventory)" \
        || fail 'cannot re-inventory the sealed Android Rust target-check inputs'
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Android Rust target-check inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$RUST_TEST_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$RUST_TEST_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$RUST_TEST_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Android Rust target-check source archive changed during execution'
elif [ "$MODE" = flutter-model-tests ]; then
    focused_inputs_after="$(flutter_model_input_inventory)" \
        || fail 'cannot re-inventory sealed focused Flutter inputs'
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed focused-test inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$FLUTTER_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$FLUTTER_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$FLUTTER_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Flutter-test source archive changed during execution'
elif [ "$MODE" = android-owner-tests ]; then
    focused_inputs_after="$(android_owner_input_inventory)" \
        || fail 'cannot re-inventory the sealed Android owner-state inputs'
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Android owner-state inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$ANDROID_OWNER_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$ANDROID_OWNER_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$ANDROID_OWNER_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Android owner-state source archive changed during execution'
elif [ "$MODE" = android-peer-build ]; then
    focused_inputs_after="$(android_peer_input_inventory)" \
        || fail 'cannot re-inventory the sealed Android peer inputs'
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Android peer inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$ANDROID_EMULATOR_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Android peer source archive changed during execution'
elif [ "$MODE" = cm-file-replay ]; then
    [ "$(cm_pa_input_inventory)" = "$focused_inputs_before" ] \
        && [ "$(/usr/bin/sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'CM file replay inputs changed during execution'
elif [ "$MODE" = android-emulator-runtime ]; then
    focused_inputs_after="$(android_emulator_runtime_input_inventory)" \
        || fail 'cannot re-inventory the sealed Android runtime inputs'
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Android runtime inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$ANDROID_EMULATOR_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Android emulator runtime harness source archive changed during execution'
    [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ANDROID_ARTIFACT_INPUT_FD")" = \
      "$ANDROID_ARTIFACT_INPUT_ID" ] \
        && [ "$(android_runtime_artifact_inventory)" = \
             "$ANDROID_ARTIFACT_INPUT_INVENTORY" ] \
        || fail 'commit-bound Android runtime artifact changed during execution'
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ANDROID_PEER_INPUT_FD")" = "$ANDROID_PEER_INPUT_ID" ] \
            && [ "$(android_peer_runtime_inventory)" = "$ANDROID_PEER_INPUT_INVENTORY" ] \
            || fail 'source-bound Android peer capsule changed during execution'
    fi
elif [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ]; then
    focused_inputs_after="$(android_emulator_input_inventory)" \
        || fail 'cannot re-inventory the sealed Android emulator inputs'
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Android emulator inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$ANDROID_EMULATOR_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Android emulator source archive changed during execution'
elif [ "$MODE" = flutter-peer-presentation ]; then
    focused_inputs_after="$(flutter_peer_input_inventory)"
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Flutter full-peer inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$FLUTTER_PEER_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$FLUTTER_PEER_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$FLUTTER_PEER_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Flutter-peer source archive changed during execution'
    if [ "$FLUTTER_APP_REPLAY" -eq 1 ]; then
        [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$FLUTTER_APP_INPUT_FD")" = "$FLUTTER_APP_INPUT_ID" ] \
            && [ "$(linux_flutter_app_inventory)" = "$FLUTTER_APP_INPUT_INVENTORY" ] \
            || fail 'Linux Flutter app capsule changed during replay'
    fi
    [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$FLUTTER_APP_ENGINE_FD")" = "$FLUTTER_APP_ENGINE_ID" ] \
        && [ "$(linux_flutter_engine_inventory)" = "$FLUTTER_APP_ENGINE_INVENTORY" ] \
        || fail 'selected Linux Flutter engine capsule changed during the workload'
elif [ "$MODE" = dart-audit ]; then
    focused_inputs_after="$(
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS"
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$DART_AUDIT_IMAGE_ARCHIVE"
        /usr/bin/sha256sum -- "$DART_AUDIT_IMAGE_ARCHIVE"
    )"
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Dart-audit image input changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$DART_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$DART_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$DART_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Dart-audit source archive changed during execution'
elif [ "$MODE" = rust-audit ]; then
    focused_inputs_after="$(
        /usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ONLINE_INPUTS" "$CARGO_VENDOR_ROOT"
        /usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
            "$CARGO_VENDOR_CONFIG" "$RUST_AUDIT_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
        /usr/bin/sha256sum -- \
            "$CARGO_VENDOR_CONFIG" "$RUST_AUDIT_IMAGE_ARCHIVE" "$VIRTIOFSD_PACKAGE"
    )"
    [ "$focused_inputs_after" = "$focused_inputs_before" ] \
        || fail 'sealed Rust-audit inputs changed during execution'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$RUST_AUDIT_SOURCE_ARCHIVE")" = \
      "$HOST_UID:$HOST_GID:400:1" ] \
        && [ "$(/usr/bin/sha256sum "$RUST_AUDIT_SOURCE_ARCHIVE" | /usr/bin/awk '{ print $1 }')" = \
             "$RUST_AUDIT_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Rust-audit source archive changed during execution'
fi
if [ "$MODE" = debian-systemd-lifecycle ]; then
    [ "$(/usr/bin/stat -c '%d:%i:%s:%u:%g:%a:%h' -- "$LIFECYCLE_ARTIFACT")" = \
      "$LIFECYCLE_ARTIFACT_ID" ] \
        || fail 'lifecycle artifact identity changed during execution'
    [ "$(/usr/bin/sha256sum "$LIFECYCLE_ARTIFACT" | /usr/bin/awk '{ print $1 }')" = \
      "$LIFECYCLE_ARTIFACT_SHA256" ] \
        || fail 'lifecycle artifact bytes changed during execution'
    [ "$(/usr/bin/stat -c '%d:%i:%s:%u:%g:%a:%h' -- "$DEV_CHECK_ARCHIVE")" = \
      "$DEV_CHECK_ARCHIVE_ID" ] \
        || fail 'devcheck archive identity changed during execution'
    verify_sha256 "$DEV_CHECK_ARCHIVE" "$SHA256_DEV_CHECK_IMAGE_ARCHIVE"
fi

if /usr/bin/grep -Eq 'Buffer I/O error on dev vda|I/O error, dev vda|EXT4-fs.*(I/O error|Aborting journal|Remounting filesystem read-only)' "$SERIAL_LOG"; then
    fail 'owned guest filesystem failed; refusing artifact publication and runtime acceptance'
fi

if [ "$MODE" = android-emulator-app ]; then
    publish_android_runtime_artifact
elif [ "$MODE" = android-peer-build ]; then
    publish_android_peer_artifact
fi
/usr/bin/printf 'VERIFIER_VM_HOST_LISTENER_AUDIT=pass complete_snapshots=before,during,after owned_ip_sockets=kernel-denied external_delta=unattributed inventory=protocol-endpoint-only process_inventory=absent\n'
if [ "$FLUTTER_INSTALLED_SETTINGS" -ne 0 ]; then
    [ "$(installed_settings_input_inventory)" = "$installed_settings_inputs_before" ] \
        || fail 'installed settings inputs changed during execution'
fi
if [ "$MODE" = linux-service-receiver-tests ]; then
    [ "$(linux_receiver_input_inventory)" = "$linux_receiver_inputs_before" ] \
        && [ "$(android_peer_runtime_inventory)" = "$ANDROID_PEER_INPUT_INVENTORY" ] \
        && [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ANDROID_PEER_INPUT_FD")" = "$ANDROID_PEER_INPUT_ID" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'installed Linux receiver source or immutable inputs changed'
fi
if [ "$MODE" = android-frame-tests ] || [ "$MODE" = x11-display-tests ]; then
    [ "$(android_frame_input_inventory)" = "$frame_inputs_before" ] \
        || fail 'Android frame-test inputs changed during execution'
    [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'focused X11 native test source changed during execution'
fi
[ "$(/usr/bin/sha256sum "$LINUX_FLUTTER_ARTIFACT_SOURCE" "$LINUX_FLUTTER_ARTIFACT_TEST")" = "$linux_flutter_sources_before" ] \
    || fail 'Linux app-capsule source changed during execution'
[ "$(/usr/bin/sha256sum "$VM_HOST_NETWORK_SOURCE" "$VM_HOST_NETWORK_TEST" "$VM_RUN_SOCKETS_SOURCE")" = "$host_network_sources_before" ] \
    || fail 'host network policy or fixture source changed'
if [ "$MODE" = dependency-inventory ]; then
    [ "$(
        cd "$REPO_ROOT"
        /usr/bin/sha256sum "$inventory_index" "${inventory_sources[@]}"
        /usr/bin/find .github/workflows -printf '%P:%y:%D:%i:%U:%G:%m:%s:%T@:%C@\n' | LC_ALL=C /usr/bin/sort
    )" = "$inventory_sources_before" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'dependency inventory source or index changed'
fi
if [ "$MODE" = media-kernel-tests ] || [ "$FLUTTER_CAMERA_NATIVE" -eq 1 ]; then
    [ "$(/usr/bin/sha256sum "${media_sources[@]}")" = "$media_inputs_before" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$media_commit" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'media kernel source or inputs changed during execution'
fi
if [ "$MODE" = ledger-token-count ]; then
    [ "$(/usr/bin/sha256sum "${ledger_count_sources[@]}")" = "$ledger_token_inputs_before" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'ledger token-count source or inputs changed during execution'
fi
if { [ "$MODE" = debian-polkit-tests ] || [ "$MODE" = debian-elf-role-tests ] || [ "$MODE" = debian-package-tests ]; }; then
    [ "$(/usr/bin/sha256sum "$DEBIAN_CONTROL_SOURCE" "$DEBIAN_PACKAGE_AUTHORITY_SOURCE")" = "$debian_polkit_sources_before" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'Debian polkit-test source changed during execution'
fi
if [ "$MODE" = pe-canonicalizer-tests ]; then
    [ "$(/usr/bin/sha256sum "$PE_CANONICALIZER_SOURCE")" = "$pe_canonicalizer_before" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'PE canonicalizer source changed during execution'
fi
if [ "$MODE" = windows-service-result-tests ]; then
    [ "$(/usr/bin/sha256sum "$WINDOWS_SERVICE_RESULT_SOURCE" "$WINDOWS_SERVICE_HASH_TEST")" = "$windows_result_sources_before" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'Windows service-result source changed during execution'
fi
if [ "$MODE" = debian-maintainer-tests ]; then
    [ "$(/usr/bin/sha256sum "${debian_maintainer_sources[@]}")" = "$debian_maintainer_sources_before" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'Debian maintainer source changed during execution'
fi
if [ "$MODE" = fixed-archive-tests ]; then
    [ "$(/usr/bin/sha256sum "$FIXED_ARCHIVE_HELPER" \
        "$FIXED_ARCHIVE_MANIFEST" "$FIXED_ARCHIVE_WINDOWS_TOOLS" "$BASE_METADATA_TEST" "$BASE_METADATA_SOURCE" \
        "$FIXED_ARCHIVE_WIX_RETIRE")" = "$fixed_archive_sources_before" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'fixed-archive admitted source changed during execution'
fi
if [ "$MODE" = linux-flutter-artifact-tests ]; then
    [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        || fail 'Linux app-capsule admitted commit/tree changed during execution'
fi
if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
    [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FLUTTER_PEER_SOURCE_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FLUTTER_PEER_SOURCE_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'Linux Flutter app build source changed during execution'
    publish_linux_flutter_app_artifact
fi
if [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
    [ "$(engine_prepare_input_inventory)" = "$engine_prepare_inputs_before" ] \
        && [ "$(/usr/bin/sha256sum "$ENGINE_PREPARE_SOURCE" "$ENGINE_RETIREMENT_PATCH" "$ENGINE_RETIREMENT_TEST" "$ENGINE_SETTINGS_TEST" "$ENGINE_COMPOSITOR_TEST")" = "$engine_prepare_source_before" ] \
        || fail 'engine preparation input/source postcondition differs'
    [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'engine preparation source changed during execution'
    if [ "$MODE" = linux-flutter-engine-build ]; then
        [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ARTIFACT_OUTPUT_PARENT")" = \
          "$ARTIFACT_OUTPUT_PARENT_ID:$HOST_UID:$HOST_GID:700" ] \
            && [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ARTIFACT_OUTPUT_FD")" = "$ARTIFACT_OUTPUT_PARENT_ID" ] \
            || fail 'engine artifact output authority changed'
        pending_path="$ARTIFACT_OUTPUT_PARENT/$ENGINE_ARTIFACT_PENDING"
        [ -d "$pending_path" ] && [ ! -L "$pending_path" ] \
            && [ "$(/usr/bin/sha256sum "$pending_path/flutter-linux-engine.tar" | /usr/bin/awk '{print $1}')" = "$ENGINE_ARTIFACT_SHA256" ] \
            || fail 'engine artifact bytes differ from the complete VM receipt'
        /usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/python3 -I -S \
            "$ARTIFACT_RESULT_PUBLISHER_SOURCE" --commit --artifact-kind flutter-linux-engine \
            --output-parent "$ARTIFACT_OUTPUT_PARENT" --output-parent-identity "$ARTIFACT_OUTPUT_PARENT_ID" \
            --pending "$ENGINE_ARTIFACT_PENDING" --pending-identity "$(/usr/bin/stat -c '%d:%i' -- "$pending_path")" \
            --destination linux-x86_64-engine \
            || fail 'engine artifact inert no-clobber publication failed'
        ARTIFACT_PUBLISHED=1
    fi
fi
if [ "$MODE" = libyuv-port-tests ]; then
    [ "$(/usr/bin/sha256sum "${libyuv_sources[@]}" "$libyuv_archive" "$DEB_BUILDER_ARCHIVE")" = "$libyuv_inputs_before" ] \
        || fail 'libyuv port source or inputs changed during execution'
fi
if [ "$MODE" = linux-launcher-tests ]; then
    [ "$(/usr/bin/sha256sum "${launcher_sources[@]}")" = "$launcher_sources_before" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{commit}')" = "$FOCUSED_TEST_COMMIT" ] \
        && [ "$(git_closed -C "$REPO_ROOT" rev-parse 'HEAD^{tree}')" = "$FOCUSED_TEST_TREE" ] \
        && [ -z "$(git_closed -C "$REPO_ROOT" status --porcelain=v1 --untracked-files=all)" ] \
        || fail 'Linux launcher source changed during execution'
fi
if [ "$MODE" = debian-package-tests ] || [ "$MODE" = linux-launcher-tests ]; then
    [ "$(/usr/bin/sha256sum "$DEV_CHECK_IMAGE_ARCHIVE" "$REPO_ROOT/res/com.carriez.RustDesk.policy")" = "$debian_package_inputs_before" ] \
        || fail 'Debian package-test compiler image or policy changed during execution'
fi
RUN_COMPLETE=1
if [ "$BASE_READONLY_TEST" -eq 1 ]; then
    printf 'VERIFIER_VM_BASE_READONLY=pass host_uid=%s commit=%s tree=%s profile=444 source=private-copy boot=actual assets=cold-derived scratch=ssd canonical=unchanged overrides=forbidden network=none cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
fi
if [ "$MODE" = network-impairment-probe ]; then
    printf 'NETWORK_IMPAIRMENT_PROBE_OUTER=pass host_uid=%s commit=%s tree=%s network=none fixture=receiver-ingress product=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = authority-smoke ]; then
    printf 'VERIFIER_VM_OUTER_AUTHORITY=pass host_uid=%s network=none boot=direct kernel=sha256 initrd=sha256 channels=unix listeners=no-harness-addition base=sha512 docker=sha256 output_bound=%s cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$SERIAL_LIMIT" "$vm_elapsed_seconds"
elif [ "$MODE" = android-execution-probe ]; then
    printf 'ANDROID_EXECUTION_PROBE_OUTER=pass host_uid=%s network=none boot=direct kernel=sha256 initrd=sha256 channels=unix listeners=no-harness-addition base=sha512 docker=guest-only emulator=unexecuted module_loads=none device_changes=none cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$vm_elapsed_seconds"
elif [ "$MODE" = linux-flutter-engine-build ]; then
    printf 'FLUTTER_ENGINE_BUILD_OUTER=pass host_uid=%s commit=%s tree=%s sha256=%s network=none listeners=no-harness-addition inputs=readonly-landlocked artifact=inert app_execution=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$ENGINE_ARTIFACT_SHA256" "$vm_elapsed_seconds"
elif [ "$MODE" = linux-flutter-engine-prepare ]; then
    printf 'FLUTTER_ENGINE_PREPARE_OUTER=pass host_uid=%s commit=%s tree=%s graph=%s metadata=%s sysroots=%s network=none listeners=no-harness-addition inputs=readonly-landlocked engine_build=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
        "$SHA256_FLUTTER_ENGINE_GRAPH_MANIFEST" "$SHA256_FLUTTER_ENGINE_GIT_METADATA_MANIFEST" \
        "$SHA256_FLUTTER_ENGINE_SYSROOTS_MANIFEST" "$vm_elapsed_seconds"
elif [ "$MODE" = android-runtime-log-tests ]; then
    printf 'ANDROID_RUNTIME_LOG_TESTS_OUTER=pass host_uid=%s network=none boot=direct kernel=sha256 initrd=sha256 channels=unix listeners=no-harness-addition base=sha512 docker=guest-only product=unexecuted scope=real-log-lifetime cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$vm_elapsed_seconds"
elif [ "$MODE" = fixed-archive-tests ]; then
    printf 'FIXED_ARCHIVE_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly product=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = pe-canonicalizer-tests ]; then
    printf 'PE_CANONICALIZER_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly windows=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = windows-service-result-tests ]; then
    printf 'WINDOWS_SERVICE_RESULT_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly windows=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = libyuv-port-tests ]; then
    printf '%s\n%s\n%s\n' "$libyuv_port_result" "$libyuv_port_compiler" "$libyuv_port_cpu"
    printf 'LIBYUV_PORT_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly scope=x64-gcc8-patched-port neon=no avx512_kernel=no windows=no shipped_library=no cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = linux-launcher-tests ]; then
    printf 'LINUX_LAUNCHER_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly library=fixture gui=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = debian-elf-role-tests ]; then
    printf 'DEBIAN_ELF_ROLE_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly product=unexecuted scope=debian-elf-partition cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = debian-package-tests ]; then
    printf 'DEBIAN_PACKAGE_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = debian-polkit-tests ]; then
    printf 'DEBIAN_POLKIT_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only receiver=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = debian-maintainer-tests ]; then
    printf 'DEBIAN_MAINTAINER_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly authority=guest-root product=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = host-network-tests ]; then
    printf 'VM_HOST_NETWORK_OUTER=pass host_uid=%s commit=%s tree=%s helper_sha256=%s fixture_sha256=%s network=none cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
        "$(/usr/bin/sha256sum "$VM_HOST_NETWORK_SOURCE" | /usr/bin/awk '{print $1}')" \
        "$(/usr/bin/sha256sum "$VM_HOST_NETWORK_TEST" | /usr/bin/awk '{print $1}')" "$vm_elapsed_seconds"
elif [ "$MODE" = dependency-inventory ]; then
    printf 'DEPENDENCY_INVENTORY_OUTER=pass host_uid=%s commit=%s tree=%s index_sha256=%s helper_sha256=%s network=none listeners=no-harness-addition source=readonly product=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$inventory_index_sha" "$inventory_helper_sha" "$vm_elapsed_seconds"
elif [ "$MODE" = media-kernel-tests ]; then
    printf 'MEDIA_KERNEL_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition storage=bounded-ram qemu=one handoff=kexec product=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = ledger-token-count ]; then
    printf 'LEDGER_TOKEN_COUNT_OUTER=pass host_uid=%s commit=%s tree=%s input_sha256=%s recipe_sha256=%s network=none listeners=no-harness-addition inputs=readonly product=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$ledger_input_sha" "$ledger_recipe_sha" "$vm_elapsed_seconds"
elif [ "$MODE" = linux-service-receiver-tests ]; then
    if [ "$LINUX_RECEIVER_PROFILE" = owner-access ]; then
        printf 'LINUX_SERVICE_OWNER_ACCESS_VM_OUTER=pass harness=%s peer_commit=%s manifest_sha256=%s binary_sha256=%s network=none cleanup=joined elapsed_seconds=%s\n' \
            "$FOCUSED_TEST_COMMIT" "$ANDROID_RUNTIME_PEER_COMMIT" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = limiter ]; then
        printf 'LINUX_SERVICE_LIMITER_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s cases=21 logins=9 live_roundtrips=45 eof=12 fixture=installed-layout unit=shipped logind=actual network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = openrc ]; then
        printf 'LINUX_OPENRC_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s generations=2 restarts=1 stops=1 logins=2 fixture=installed-layout manager=openrc script=shipped logind=actual network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = handoff ]; then
        printf 'LINUX_SERVICE_HANDOFF_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s supervisors=1 children=2 handoffs=1 logins=2 fixture=installed-layout unit=shipped logind=actual seats=none network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = parent-death ]; then
        printf 'LINUX_SERVICE_PARENT_DEATH_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s generations=2 crashes=1 logins=2 fixture=installed-layout manager=absent logind=actual network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = record-cleanup ]; then
        printf 'LINUX_SERVICE_RECORD_CLEANUP_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s faults=1 post_reap_signals=0 cpace=1 fixture=installed-layout trace=actual-syscalls network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = stopped-child ]; then
        printf 'LINUX_SERVICE_STOPPED_CHILD_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s generations=2 stopped=1 held=4 restarts=0 cpace=2 fixture=installed-layout unit=shipped logind=actual network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = recovery-refusal ]; then
        printf 'LINUX_SERVICE_RECOVERY_REFUSAL_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s cases=5 refused=5 actors=2 control=installed-cpace fixture=debug-live-record namespace=inotify network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = child-crash ]; then
        printf 'LINUX_SERVICE_CHILD_CRASH_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s supervisors=1 children=2 crashes=1 restarts=0 logins=2 fixture=installed-layout unit=shipped logind=actual child=supervised network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = crash ]; then
        printf 'LINUX_SERVICE_CRASH_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s generations=2 crashes=1 restarts=1 logins=2 fixture=installed-layout unit=shipped logind=actual child=supervised network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = desktop-exclusive ]; then
        printf 'LINUX_SERVICE_DESKTOP_EXCLUSIVE_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s generations=2 duplicates=6 refused=6 logind=actual child=supervised logins=2 fixture=installed-layout unit=shipped legacy=unchanged network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = exclusive ]; then
        printf 'LINUX_SERVICE_EXCLUSIVE_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s generations=2 duplicates=6 refused=6 fixture=installed-layout unit=shipped legacy=unchanged network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = collision ]; then
        printf 'LINUX_SERVICE_COLLISION_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s cases=24 refusals=12 starts=12 fixture=installed-layout unit=shipped legacy=unchanged network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = incumbent ]; then
        printf 'LINUX_SERVICE_INCUMBENT_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s cases=6 refusals=3 starts=3 fixture=installed-layout unit=shipped legacy=unchanged network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = startup ]; then
        printf 'LINUX_SERVICE_STARTUP_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s cases=4 refusals=2 starts=2 fixture=installed-layout unit=shipped legacy=unchanged network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = committed-requester-exit ]; then
        printf 'LINUX_SERVICE_COMMITTED_EXIT_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s probe_sha256=%s cpace=4 stale_refusals=2 admitted_exits=1 restarts=1 admin_grants=2 fresh_refusals=1 fixture=installed-layout polkit=actual logind=actual child=supervised network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$linux_receiver_probe_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = authorization-timeout ]; then
        printf 'LINUX_SERVICE_AUTHORIZATION_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s probe_sha256=%s cases=4 cpace=4 timeouts=1 root_grants=2 admin_grants=1 fresh_refusals=1 fixture=installed-layout polkit=actual logind=actual child=supervised network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$linux_receiver_probe_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = network-drain ]; then
        printf 'LINUX_SERVICE_NETWORK_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s probe_sha256=%s cases=4 cpace=3 network_drains=1 admin_grants=1 fresh_refusals=1 fixture=installed-layout polkit=actual logind=actual child=supervised network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$linux_receiver_probe_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = convergence-failure ]; then
        printf 'LINUX_SERVICE_CONVERGENCE_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s probe_sha256=%s cases=4 cpace=3 stale_refusals=1 convergence_failures=1 admin_grants=1 fresh_refusals=1 recovery_window=600 fixture=installed-layout polkit=actual logind=actual child=supervised network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$linux_receiver_probe_sha" "$vm_elapsed_seconds"
    elif [ "$LINUX_RECEIVER_PROFILE" = notification-failure ]; then
        printf 'LINUX_SERVICE_NOTIFICATION_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s probe_sha256=%s cases=4 cpace=3 stale_refusals=1 notification_failures=1 admin_grants=1 fresh_refusals=1 recovery_window=600 fixture=installed-layout polkit=actual logind=actual child=supervised network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$linux_receiver_probe_sha" "$vm_elapsed_seconds"
    else
        printf 'LINUX_SERVICE_RECEIVER_VM_OUTER=pass host_uid=%s harness=%s harness_tree=%s peer_commit=%s peer_tree=%s manifest_sha256=%s binary_sha256=%s probe_sha256=%s cases=17 cpace=15 file_peers=5 stale_refusals=4 races=2 proxy_control=1 admin_grants=1 admin_failures=1 fresh_refusals=1 requester_exits=1 agent_exits=1 supervisor_shutdowns=1 admitted_shutdowns=1 unit_stops=1 session_revocations=1 fixture=installed-layout polkit=actual logind=actual child=supervised network=none listeners=no-harness-addition inputs=readonly-landlocked docker=retired cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" \
            "$ANDROID_RUNTIME_PEER_COMMIT" "$ANDROID_RUNTIME_PEER_TREE" \
            "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" "$linux_receiver_binary_sha" "$linux_receiver_probe_sha" "$vm_elapsed_seconds"
    fi
elif [ "$MODE" = x11-display-tests ]; then
    if [ "$X11_CLIPBOARD_ONLY" -eq 1 ]; then
        printf 'CLIPBOARD_LISTENER_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=linux-clipboard-component full_app_acceptance=false cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
    elif [ "$X11_KEY_INPUT_ONLY" -eq 1 ]; then
        printf 'XDO_KEY_INPUT_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=xdo-key-components full_app_acceptance=false cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
    elif [ "$X11_FOCUS_ONLY" -eq 1 ]; then
        printf 'X11_FOCUS_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=x11-focus-components full_app_acceptance=false cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
    elif [ "$X11_CAPTURE_MAPPING_ONLY" -eq 1 ]; then
        printf 'X11_CAPTURE_MAPPING_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=x11-capture-mapping-component full_app_acceptance=false cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
    elif [ "$X11_CAPTURE_AUTH_ONLY" -eq 1 ]; then
        printf 'X11_CAPTURE_AUTH_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=x11-capture-auth-component full_app_acceptance=false cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
    elif [ "$X11_CONTEXTS_ONLY" -eq 1 ]; then
        printf 'X11_CONTEXTS_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=x11-native-context-component full_app_acceptance=false cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
    elif [ "$X11_MONITOR_TOPOLOGY_ONLY" -eq 1 ]; then
        printf 'X11_MONITOR_TOPOLOGY_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=x11-capture-component full_app_acceptance=false cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
    elif [ "$X11_CURSOR_IMAGE_ONLY" -eq 1 ]; then
        printf 'LINUX_CURSOR_IMAGE_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=native-cursor-component full_app_acceptance=false cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
    else
        printf 'X11_DISPLAY_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=x11-native-owner-and-capture-components full_app_acceptance=false cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
    fi
elif [ "$MODE" = android-frame-tests ]; then
    printf 'ANDROID_FRAME_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=unexecuted cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = linux-flutter-artifact-tests ]; then
    printf 'LINUX_FLUTTER_ARTIFACT_TESTS_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly docker=guest-only product=unexecuted scope=filesystem-elf-capsule cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FOCUSED_TEST_COMMIT" "$FOCUSED_TEST_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = debian-systemd-lifecycle ]; then
    printf 'VERIFIER_VM_OUTER_AUTHORITY=pass host_uid=%s network=none boot=direct kernel=sha256 initrd=sha256 channels=unix listeners=no-harness-addition base=sha512 docker=sha256 mode=debian-systemd-lifecycle output_bound=%s cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$SERIAL_LIMIT" "$vm_elapsed_seconds"
elif [ "$MODE" = hbb-common-fs ]; then
    if [ "$HBB_FUSE_READ_TESTS" -eq 1 ]; then
        printf 'FUSE_READ_COMPONENT_VM_OUTER=pass host_uid=%s commit=%s tree=%s artifact_sha256=%s scope=production-library-read-path mounted_fuse=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$HBB_SEND_DIGEST_TESTS" -eq 1 ]; then
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE 'test fs::(tests::(send_(digest_|read_buffer_)|read_step_|transfer_resume_)|file_block::tests::allocation_refusal_)[a-z_]+ \.\.\. ok|test tcp::writer_lifetime_tests::read_jobs_retire_before_native_writer_pressure_errors \.\.\. ok|SEND_DIGEST_(BEFORE|SIZE)=.*|SEND_READ_ALLOCATION(_CASE)?=.*|FILE_COMPRESSION_(ALLOCATION|CASE)=.*|READ_TERMINAL_RETIREMENT(_CASE)?=.*|READ_NONTERMINAL_RETIREMENT=.*|READ_JOB_BACKPRESSURE(_CASE)?=.*|READ_ROUND_ROBIN(_CASE)?=.*|READ_CONFIRMATION_READY=.*|TRANSFER_RESUME_.*'
        printf 'FILE_SEND_DIGEST_VM_OUTER=pass host_uid=%s commit=%s tree=%s artifact_sha256=%s scope=transfer-resume-and-send-admission network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = config-options ]; then
        printf 'CONFIG_OPTIONS_VM_OUTER=pass host_uid=%s commit=%s tree=%s artifact_sha256=%s scope=production-option-persistence-and-at-rest-compatibility network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = writer-retirement ]; then
        printf 'WRITER_RETIREMENT_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=48 artifact_sha256=%s scope=transport-writer-retirement-and-direct-address-helpers network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = version-number ]; then
        printf 'VERSION_NUMBER_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=1 artifact_sha256=%s scope=optimized-production-library-version-arithmetic network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = nfc-conformance ]; then
        printf 'NFC_CONFORMANCE_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=3 artifact_sha256=%s scope=production-nfc-unicode-15.1 network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = prs-derivation ]; then
        printf 'PRS_DERIVATION_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=1 artifact_sha256=%s scope=production-password-derivation network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = guess-limiter ]; then
        printf 'GUESS_LIMITER_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=3 artifact_sha256=%s scope=source-accounting-capacity-and-real-time-recovery network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = file-logging ]; then
        printf 'FILE_LOGGING_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=6 artifact_sha256=%s scope=production-file-logger network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = file-send-log ]; then
        printf 'FILE_SEND_LOG_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=4 artifact_sha256=%s scope=production-sender-terminal-reporting network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = protobuf-parser ]; then
        printf 'PROTOBUF_PARSER_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=8 artifact_sha256=%s scope=generated-parser network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = tcp-key-transition ]; then
        printf 'TCP_KEY_TRANSITION_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=6 artifact_sha256=%s scope=production-transport-key-transition network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = compression ]; then
        printf 'COMPRESSION_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=9 artifact_sha256=%s scope=shared-and-file-block-decompression network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    else
    printf 'HBB_COMMON_FS_VM_OUTER=pass host_uid=%s commit=%s tree=%s artifact_sha256=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
        "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    if [ "$HBB_LOGIND_NATIVE" -eq 1 ]; then
        printf 'LINUX_LOGINCTL_NATIVE_VM_OUTER=pass host_uid=%s commit=%s tree=%s artifact_sha256=%s scope=logind-session-selection installed=unexecuted network=none listeners=no-harness-addition docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$HBB_COMMON_FS_ARTIFACT_SHA256" "$vm_elapsed_seconds"
    fi
    fi
elif [ "$MODE" = cpace-recovery-tests ]; then
    printf 'CPACE_RECOVERY_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
elif [ "$MODE" = linux-pa-authority-tests ]; then
    if [ "$LINUX_PA_PLAYBACK" -eq 1 ]; then
    printf 'LINUX_PA_PLAYBACK_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-audio-handler-native-finality network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    else
    printf 'LINUX_PA_AUTHORITY_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=pa-admission-wire-native-capture network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    fi
elif [ "$MODE" = linux-ipc-parent-tests ]; then
    printf 'LINUX_IPC_PARENT_VM_OUTER=pass host_uid=%s commit=%s tree=%s artifact_sha256=%s cases=14 network=none listeners=no-harness-addition inputs=readonly-landlocked root=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
        "$IPC_PARENT_ARTIFACT_SHA256" "$vm_elapsed_seconds"
elif [ "$MODE" = linux-systemd-notification-tests ]; then
    printf 'LINUX_NOTIFICATION_VM_OUTER=pass host_uid=%s commit=%s tree=%s artifact_sha256=%s scope=production-notification-kernel-datagrams network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
        "$NOTIFICATION_ARTIFACT_SHA256" "$vm_elapsed_seconds"
elif [ "$MODE" = linux-service-uid-tests ]; then
    printf 'LINUX_SERVICE_UID_VM_OUTER=pass host_uid=%s commit=%s tree=%s artifact_sha256=%s target=linux-x86_64 scope=production-uid-policy-and-extracted-helper-selectors-and-kernel-identity network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
        "$UID_POLICY_ARTIFACT_SHA256" "$vm_elapsed_seconds"
elif [ "$MODE" = android-rust-lifecycle-tests ]; then
    if [ "$RUST_TEST_PROFILE" = linux-password-admission ]; then
        printf 'LINUX_PASSWORD_ADMISSION_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-linux-password-coordinator-and-raw-transport installed=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = cliprdr-read ]; then
        printf 'CLIPRDR_READ_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=12 baseline_failed=7 baseline_controls=5 scope=portable-production-C-reader windows=unexecuted concurrency=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = control-egress ]; then
        printf 'CONTROL_EGRESS_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=94 scope=production-control-cm-egress-and-framing network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = android-key-modifiers ]; then
        printf 'ANDROID_KEY_MODIFIERS_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=8 scope=production-android-modifier-rewrite android=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = file-block ]; then
        printf 'FILE_BLOCK_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=16 scope=production-file-block-decoder-and-compressor network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = fusermount-process ]; then
        printf 'FUSE_PROCESS_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=44 scope=production-helper-and-root-dispatch network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = fusermount-fd ]; then
        printf 'FUSE_FD_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=9 scope=production-descriptor-transfer network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = audio-buffer ]; then
        printf 'AUDIO_BUFFER_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=28 scope=production-portable-pcm-buffer network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = audio-mailbox ]; then
        printf 'AUDIO_MAILBOX_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=53 scope=production-mailbox-and-generated-protobuf network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = resolution-restoration ]; then
        printf 'RESOLUTION_RESTORATION_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=6 scope=production-record-identity-with-callback-fixtures network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = file-receive-caller ]; then
        printf 'FILE_RECEIVE_PARENT_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=44 scope=complete-parent-file-receive-callers network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = cm-duration ]; then
        printf '%s\n' "${cm_duration_artifacts[@]}"
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE 'test ui_cm_interface::tests::cm_connection_duration_[a-z_]+ \.\.\. ok|CM_DURATION_(NATIVE|PROCESS)=.*'
        printf 'CM_DURATION_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=2 target=linux-x86_64 scope=production-cm-clock-and-two-process-ipc installed=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = cm-file-log ]; then
        printf '%s\n' "${cm_file_log_artifacts[@]}"
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE 'test ui_cm_interface::tests::cm_file_log_[a-z_]+ \.\.\. ok|CM_FILE_LOG_(CASE|OPERATIONS)=.*'
        printf 'CM_FILE_LOG_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=2 target=linux-x86_64 scope=production-cm-terminal-logs-and-native-unix-responses installed=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = idle-timeout ]; then
        printf '%s\n' "${idle_timeout_artifacts[@]}"
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE 'test server::connection::idle_timeout_tests::[a-z_]+ \.\.\. ok|IDLE_TIMEOUT_CASE=.*'
        printf 'IDLE_TIMEOUT_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=1 target=linux-x86_64 scope=production-config-and-idle-timer-admission installed=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = cm-read-tick ]; then
        printf '%s\n' "${cm_read_tick_artifacts[@]}"
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -oE 'test ui_cm_interface::tests::cm_read_tick_[a-z_]+ \.\.\. ok|CM_READ_TICK_(BEFORE|CURRENT|REFUSAL)=.*'
        printf 'CM_READ_TICK_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=2 target=linux-x86_64 scope=production-cm-single-job-read-tick-and-native-unix-responses installed=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = android-client-drain ]; then
        printf '%s\n' "${android_client_drain_artifacts[@]}"
        /usr/bin/grep -oE 'test (flutter::mobile_session_lifecycle_tests|client::io_loop::display_list_tests)::[a-z0-9_]+ \.\.\. ok' "$SERIAL_LOG"
        printf 'ANDROID_CLIENT_DRAIN_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=55 target=linux-x86_64 scope=production-owner-transitions-and-viewer-display-state android=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = local-file-listing ]; then
        printf '%s\n' "${local_file_listing_artifacts[@]}"
        printf 'LOCAL_FILE_LISTING_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=5 scope=generated-dart-api-to-complete-rust-cdylib network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = viewer-resume ]; then
        printf 'VIEWER_RESUME_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=24 scope=production-viewer-connection-callers-and-cli-parser network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = remote-restart ]; then
        printf 'REMOTE_RESTART_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=9 scope=production-viewer-restart-admission network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = viewer-credentials ]; then
        printf 'VIEWER_CREDENTIAL_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=10 scope=production-peer-credentials-and-exported-session-factory network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = clipboard-filetime ]; then
        printf 'CLIPBOARD_FILETIME_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=27 scope=clipboard-library-file-descriptors network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = recording-output ]; then
        printf 'RECORDING_OUTPUT_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=38 scope=scrap-library-native-webm-and-parent-check network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = viewer-video ]; then
        printf 'VIEWER_VIDEO_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=27 scope=complete-parent-library-native-decoder-and-recording-outcomes network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "${#NAMED_TEST_ARGUMENTS[@]}" -ne 0 ]; then
        printf 'NAMED_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = windows-rust-check ]; then
        printf 'WINDOWS_RUST_CHECK_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=x86_64-pc-windows-msvc evidence=type-check-only linked=no windows=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = option-ack ]; then
        printf 'OPTION_ACK_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=14 scope=complete-parent-library-option-and-keyboard-outcomes network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = video-qos-controller ]; then
        printf 'VIDEO_QOS_CONTROLLER_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=32 scope=production-controller-and-quality-application network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = video-vpx ]; then
        printf 'VIDEO_VPX_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=28 scope=production-vpx-and-screenshot-pixel-conversion network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = video-qos ]; then
        printf 'VIDEO_QOS_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=23 scope=complete-parent-library-and-probe-recovery network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = resolution-parent ]; then
        printf 'RESOLUTION_PARENT_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=3 scope=complete-parent-library-and-owned-result network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = linux-resolution-lifetime ]; then
        printf 'LINUX_RESOLUTION_LIFETIME_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=24 scope=production-command-and-owned-work-components network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = pake-allocation ]; then
        printf 'PAKE_ALLOCATION_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=21 scope=production-generator-isk-mac-no-heap network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = pake-timing ]; then
        printf 'PAKE_TIMING_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=1 scope=optimized-primitive-timing network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [[ "$RUST_TEST_PROFILE" = pake-backend-default || "$RUST_TEST_PROFILE" = pake-backend-serial ]]; then
        printf 'PAKE_BACKEND_VM_OUTER=pass host_uid=%s commit=%s tree=%s selection=%s tests=21 scope=optimized-backend-timing network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "${RUST_TEST_PROFILE#pake-backend-}" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = windows-service-protocol ]; then
        printf 'WINDOWS_SERVICE_PROTOCOL_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=7 scope=production-framed-service-protocol transport=unix-socket-pair windows=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = main-config-key ]; then
        printf 'MAIN_CONFIG_KEY_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=3 scope=production-key-schema network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = language-selection ]; then
        printf 'LANGUAGE_SELECTION_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=16 scope=production-translation config=fixture network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = windows-pointer ]; then
        printf 'WINDOWS_POINTER_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=5 scope=production-normalization windows=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = linux-resource-limits ]; then
        printf 'LINUX_RESOURCE_LIMITS_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=1 cases=16 scope=production-linux-fd-initializer app=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = linux-xrandr-query ]; then
        printf 'LINUX_XRANDR_QUERY_VM_OUTER=pass host_uid=%s commit=%s tree=%s tests=21 scope=production-query-result-and-output-identity network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = installer-package ]; then
        printf 'INSTALLER_PACKAGE_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-encoder-decoder-and-cli-contract windows=unexecuted network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = input-lifetime ]; then
        printf 'INPUT_LIFETIME_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-input-worker-global-text-lifetime network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = input-revocation ]; then
        printf 'INPUT_REVOCATION_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-peer-keyboard-revocation network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = input-release ]; then
        printf 'INPUT_RELEASE_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-key-lease-teardown network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = whiteboard-helper-lifetime ]; then
        printf 'WHITEBOARD_HELPER_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-whiteboard-core-cli-authenticated-overlay-and-finality network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = whiteboard-display-lifetime ]; then
        printf 'WHITEBOARD_DISPLAY_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-whiteboard-lifecycle-listener-and-x11-pixels network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = whiteboard-client ]; then
        printf 'WHITEBOARD_CLIENT_STATE_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-whiteboard-client-state-and-command-admission network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = whiteboard-presentation ]; then
        printf 'WHITEBOARD_PRESENTATION_STATE_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-whiteboard-presentation-state network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$vm_elapsed_seconds"
    elif [ "$RUST_TEST_PROFILE" = clipboard ]; then
        printf 'CLIPBOARD_DECODE_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=production-clipboard-sanitizer-and-write-owner network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$vm_elapsed_seconds"
    else
        printf 'ANDROID_RUST_LIFECYCLE_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=linux-x86_64 scope=listener-generation-child-convergence-exact-resource-owners-typed-viewer-keying-software-rgba-mailbox-cm-file-framing-and-admission-linux-service-uid-selection-terminal-cursor-decode network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
            "$vm_elapsed_seconds"
    fi
elif [ "$MODE" = android-rust-target-check ]; then
    printf 'ANDROID_RUST_TARGET_VM_OUTER=pass host_uid=%s commit=%s tree=%s target=aarch64-linux-android profile=focused-target-check network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-cargo-ndk-check cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$RUST_TEST_SOURCE_COMMIT" "$RUST_TEST_SOURCE_TREE" \
        "$vm_elapsed_seconds"
elif [ "$MODE" = apple-conform ]; then
    if [ "$APPLE_CURSOR_ONLY" -eq 1 ]; then
        printf 'APPLE_CURSOR_COMPILE_VM_OUTER=pass host_uid=%s commit=%s tree=%s targets=2 image=%s runtime=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=component-compile-not-native cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$APPLE_SOURCE_COMMIT" "$APPLE_SOURCE_TREE" \
            "$APPLE_CHECK_IMAGE_ID" "$APPLE_CHECK_IMAGE_CONFIG_ID" "$vm_elapsed_seconds"
    elif [ "$APPLE_FILE_MODE_ONLY" -eq 1 ]; then
        printf 'APPLE_FILE_MODE_COMPILE_VM_OUTER=pass host_uid=%s commit=%s tree=%s targets=2 cases=7 negatives=14 image=%s runtime=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=component-compile-not-native cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$APPLE_SOURCE_COMMIT" "$APPLE_SOURCE_TREE" \
            "$APPLE_CHECK_IMAGE_ID" "$APPLE_CHECK_IMAGE_CONFIG_ID" "$vm_elapsed_seconds"
    else
        printf 'APPLE_CONFORM_VM_OUTER=pass host_uid=%s commit=%s tree=%s targets=3 image=%s runtime=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=source-conformance-not-native cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$APPLE_SOURCE_COMMIT" "$APPLE_SOURCE_TREE" \
            "$APPLE_CHECK_IMAGE_ID" "$APPLE_CHECK_IMAGE_CONFIG_ID" \
            "$vm_elapsed_seconds"
    fi
elif [ "$MODE" = android-owner-tests ]; then
    printf 'ANDROID_OWNER_STATE_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked compiler_inputs=verified-copy-readonly docker=guest-only evidence=compiled-production-state-machines cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$ANDROID_OWNER_SOURCE_COMMIT" "$ANDROID_OWNER_SOURCE_TREE" \
        "$vm_elapsed_seconds"
elif [ "$MODE" = android-peer-build ]; then
    printf 'ANDROID_PEER_BUILD_VM_OUTER=pass host_uid=%s commit=%s tree=%s builder=%s manifest_sha256=%s destination=%s/linux-x86_64-peer files=7 network=none listeners=no-harness-addition inputs=readonly-landlocked output=inert docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$ANDROID_EMULATOR_SOURCE_COMMIT" \
        "$ANDROID_EMULATOR_SOURCE_TREE" "$DEV_CHECK_IMAGE_CONFIG_ID" \
        "$ANDROID_ARTIFACT_SHA256" "$ANDROID_EMULATOR_SOURCE_COMMIT" \
        "$vm_elapsed_seconds"
elif [ "$MODE" = cm-file-replay ]; then
    printf 'CM_FILE_REPLAY_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only build=guest-disposable cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$ANDROID_EMULATOR_SOURCE_COMMIT" "$ANDROID_EMULATOR_SOURCE_TREE" \
        "$vm_elapsed_seconds"
elif [ "$MODE" = android-emulator-boot ]; then
    printf 'ANDROID_EMULATOR_BOOT_VM_OUTER=pass host_uid=%s commit=%s tree=%s emulator=%s api=%s abi=x86_64 acceleration=kvm-nested gpu=swiftshader runtime=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only product=android-framework-boot-and-framebuffer cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$ANDROID_EMULATOR_SOURCE_COMMIT" \
        "$ANDROID_EMULATOR_SOURCE_TREE" "$ANDROID_EMULATOR_VERSION" \
        "$ANDROID_EMULATOR_SYSTEM_IMAGE_API" "$DEV_CHECK_IMAGE_CONFIG_ID" \
        "$vm_elapsed_seconds"
elif [ "$MODE" = android-emulator-app ]; then
    printf 'ANDROID_EMULATOR_APP_VM_OUTER=pass host_uid=%s commit=%s tree=%s emulator=%s api=%s abi=x86_64 builder=%s runtime=%s apk_sha256=%s signing=test-only artifact=published-test-only destination=%s/%s network=none listeners=no-harness-addition inputs=readonly-landlocked output=writable-landlocked docker=guest-only product=real-apk-install-launch-render cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$ANDROID_EMULATOR_SOURCE_COMMIT" \
        "$ANDROID_EMULATOR_SOURCE_TREE" "$ANDROID_EMULATOR_VERSION" \
        "$ANDROID_EMULATOR_SYSTEM_IMAGE_API" "$ANDROID_BUILDER_CONFIG_ID" \
        "$DEV_CHECK_IMAGE_CONFIG_ID" "$ANDROID_ARTIFACT_SHA256" \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$ANDROID_ARTIFACT_DESTINATION" \
        "$vm_elapsed_seconds"
elif [ "$MODE" = android-emulator-runtime ]; then
    if [ "$ANDROID_RUNTIME_SCENARIO" = recents ]; then
        android_runtime_product=real-retained-apk-direct-uiautomation-recents-ten-cycle
    elif [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        android_runtime_product=real-retained-apk-encrypted-storage-process-reload
    elif [ "$ANDROID_RUNTIME_SCENARIO" = backup-transfer ]; then
        android_runtime_product=real-retained-apk-local-backup-transfer-restore-nine-domains
    elif [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ]; then
        android_runtime_product=real-retained-apk-controlled-cm-task-relaunch-and-ui-stop
    else
        android_runtime_product=real-retained-apk-production-peer-cpace-changing-display-background-task-remove-relaunch-force-stop
    fi
    printf 'ANDROID_EMULATOR_RUNTIME_VM_OUTER=pass scenario=%s host_uid=%s harness_commit=%s harness_tree=%s artifact_commit=%s artifact_tree=%s apk_sha256=%s test_sha256=%s signing=test-only emulator=%s api=%s abi=x86_64 builder=%s runtime=%s network=none listeners=no-harness-addition inputs=readonly-landlocked artifact=readonly-landlocked docker=guest-only product=%s cleanup=joined elapsed_seconds=%s\n' \
        "$ANDROID_RUNTIME_SCENARIO" "$HOST_UID" "$ANDROID_EMULATOR_SOURCE_COMMIT" \
        "$ANDROID_EMULATOR_SOURCE_TREE" "$ANDROID_RUNTIME_ARTIFACT_COMMIT" \
        "$ANDROID_RUNTIME_ARTIFACT_TREE" "$ANDROID_RUNTIME_APK_SHA256" \
        "$ANDROID_TEST_APK_SHA256" \
        "$ANDROID_EMULATOR_VERSION" "$ANDROID_EMULATOR_SYSTEM_IMAGE_API" \
        "$ANDROID_BUILDER_CONFIG_ID" "$DEV_CHECK_IMAGE_CONFIG_ID" \
        "$android_runtime_product" "$vm_elapsed_seconds"
elif [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
    printf 'LINUX_FLUTTER_APP_BUILD_VM_OUTER=pass host_uid=%s commit=%s tree=%s manifest_sha256=%s flutter=%s epoch=%s builder=%s drivers=excluded artifact=inert network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FLUTTER_PEER_SOURCE_COMMIT" "$FLUTTER_PEER_SOURCE_TREE" \
        "$FLUTTER_APP_MANIFEST_SHA256" "$FLUTTER_PEER_FLUTTER_VERSION" "$SOURCE_DATE_EPOCH_PIN" \
        "$DEB_BUILDER_CONFIG_ID" "$vm_elapsed_seconds"
elif [ "$FLUTTER_INSTALLED_SETTINGS" -ne 0 ]; then
    printf 'LINUX_INSTALLED_SETTINGS_VM_OUTER=pass harness=%s app=%s manifest=%s network=none listeners=no-harness-addition build=absent cleanup=joined elapsed_seconds=%s\n' \
        "$FLUTTER_PEER_SOURCE_COMMIT" "$FLUTTER_APP_COMMIT" "$FLUTTER_APP_EXPECTED_MANIFEST_SHA256" "$vm_elapsed_seconds"
elif [ "$MODE" = flutter-peer-presentation ]; then
    printf 'LINUX_FLUTTER_APP_REPLAY_VM_OUTER=pass host_uid=%s harness_commit=%s harness_tree=%s app_commit=%s app_tree=%s manifest_sha256=%s network=none listeners=no-harness-addition inputs=readonly-landlocked artifact=readonly-landlocked docker=guest-only product=linux-x11-full-peer-%s build=absent cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$FLUTTER_PEER_SOURCE_COMMIT" "$FLUTTER_PEER_SOURCE_TREE" \
        "$FLUTTER_APP_COMMIT" "$FLUTTER_APP_TREE" "$FLUTTER_APP_EXPECTED_MANIFEST_SHA256" "$peer_scenario" "$vm_elapsed_seconds"
elif [ "$MODE" = dart-audit ]; then
    printf 'DART_AUDIT_VM_OUTER=pass host_uid=%s commit=%s tree=%s image=%s runtime=%s network=none listeners=no-harness-addition inputs=readonly-media docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$DART_SOURCE_COMMIT" "$DART_SOURCE_TREE" \
        "$DART_AUDIT_IMAGE_ID" "$DART_AUDIT_IMAGE_CONFIG_ID" "$vm_elapsed_seconds"
elif [ "$MODE" = rust-audit ]; then
    printf 'RUST_AUDIT_VM_OUTER=pass host_uid=%s commit=%s tree=%s image=%s runtime=%s network=none listeners=no-harness-addition inputs=readonly-media,readonly-landlocked docker=guest-only cleanup=joined elapsed_seconds=%s\n' \
        "$HOST_UID" "$RUST_AUDIT_SOURCE_COMMIT" "$RUST_AUDIT_SOURCE_TREE" \
        "$RUST_AUDIT_IMAGE_ID" "$RUST_AUDIT_IMAGE_CONFIG_ID" "$vm_elapsed_seconds"
else
    if [ "$FLUTTER_TEST_PROFILE" = frame-queue ]; then
        printf 'FLUTTER_FRAME_QUEUE_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-queue-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = direct-address ]; then
        printf 'FLUTTER_DIRECT_ADDRESS_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-address-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = file-metadata ]; then
        printf 'FLUTTER_FILE_METADATA_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-file-metadata-functions cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = keyboard-layout ]; then
        printf 'FLUTTER_KEYBOARD_LAYOUT_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-keyboard-layout-choices cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = help-button ]; then
        printf 'FLUTTER_HELP_BUTTON_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-help-button-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = menu-button ]; then
        printf 'FLUTTER_MENU_BUTTON_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-menu-button-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = draggable-divider ]; then
        printf 'FLUTTER_DRAGGABLE_DIVIDER_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-draggable-divider-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = list-search ]; then
        printf 'FLUTTER_LIST_SEARCH_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-list-search-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = hold-drag ]; then
        printf 'FLUTTER_HOLD_DRAG_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-hold-drag-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = locales ]; then
        printf 'FLUTTER_LOCALE_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-locale-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = path-labels ]; then
        printf 'FLUTTER_PATH_LABEL_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-path-label-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = setting-checkbox ]; then
        printf 'FLUTTER_SETTING_CHECKBOX_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-setting-checkbox-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = credential-badge ]; then
        printf 'FLUTTER_CREDENTIAL_BADGE_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-credential-badge-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = peer-search ]; then
        printf 'FLUTTER_PEER_SEARCH_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-peer-search-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = tab-selection ]; then
        printf 'FLUTTER_TAB_SELECTION_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-tab-selection-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = connection-page ]; then
        printf 'FLUTTER_CONNECTION_PAGE_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-desktop-connection-page cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = status-refresh ]; then
        printf 'FLUTTER_STATUS_REFRESH_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-status-refresh-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = share-rdp ]; then
        printf 'FLUTTER_SHARE_RDP_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-rdp-sharing-lifecycle-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = password-fields ]; then
        printf 'FLUTTER_PASSWORD_FIELD_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-password-field-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
        /usr/bin/tr -d '\r' <"$SERIAL_LOG" \
            | /usr/bin/grep -Eo 'LINUX_WINDOW_(CHANNEL_[A-Z]+|VALUE_OWNERSHIP)=.*|WINDOW_CHANNEL_CASE=(pass|fail) case=[a-z-]+|WINDOW_VALUE_[A-Z]+=.*'
        printf 'FLUTTER_WINDOW_DISPATCH_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-and-linux-native-channel-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = modifier-release ]; then
        printf 'FLUTTER_MODIFIER_RELEASE_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-modifier-release-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
        printf 'FLUTTER_COMBO_BOX_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-combo-box-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
        printf 'FLUTTER_IMAGE_QUALITY_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-image-quality-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = auto-disconnect ]; then
        printf 'FLUTTER_AUTO_DISCONNECT_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-auto-disconnect-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = directory-ordering ]; then
        printf 'FLUTTER_DIRECTORY_ORDERING_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-directory-ordering-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
        printf 'FLUTTER_FILE_NAVIGATION_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-file-navigation-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = peer-data ]; then
        printf 'FLUTTER_PEER_DATA_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-peer-decode-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = file-columns ]; then
        printf 'FLUTTER_FILE_COLUMNS_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-file-columns-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = file-search ]; then
        printf 'FLUTTER_FILE_SEARCH_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-file-search-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = screenshot-save ]; then
        printf 'FLUTTER_SCREENSHOT_SAVE_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-screenshot-save-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes ]; then
        printf 'FLUTTER_CLIPBOARD_KEYSTROKES_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-clipboard-keystrokes-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons ]; then
        printf 'FLUTTER_VIRTUAL_MOUSE_BUTTONS_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-virtual-mouse-buttons-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = virtual-joystick ]; then
        printf 'FLUTTER_VIRTUAL_JOYSTICK_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-virtual-joystick-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = floating-position ]; then
        printf 'FLUTTER_FLOATING_POSITION_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-floating-position-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = restart-dialog ]; then
        printf 'FLUTTER_RESTART_DIALOG_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-restart-dialog-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = custom-scale ]; then
        printf 'FLUTTER_CUSTOM_SCALE_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-custom-scale-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = trackpad-speed ]; then
        printf 'FLUTTER_TRACKPAD_SPEED_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-trackpad-speed-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
        printf 'FLUTTER_AUDIO_INPUT_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-audio-input-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = reconnect ]; then
        printf 'FLUTTER_RECONNECT_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-reconnect-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
        printf 'FLUTTER_FILE_PROGRESS_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-file-progress-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = connect-password ]; then
        printf 'FLUTTER_CONNECT_PASSWORD_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-connect-password-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
        printf 'FLUTTER_CREDENTIAL_DIALOG_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-credential-dialog-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = cm-duration ]; then
        printf 'FLUTTER_CM_DURATION_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-cm-duration-native-doubles cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [[ "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme ]]; then
        printf 'FLUTTER_SETTINGS_NAVIGATION_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=rendered-settings-native-doubles cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    elif [ "$FLUTTER_TEST_PROFILE" = terminal-output ]; then
        printf 'FLUTTER_TERMINAL_OUTPUT_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=production-dart-terminal-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    else
        printf 'FLUTTER_MODEL_TESTS_VM_OUTER=pass host_uid=%s commit=%s tree=%s network=none listeners=no-harness-addition inputs=readonly-landlocked docker=guest-only evidence=generated-bridge-model-tests cleanup=joined elapsed_seconds=%s\n' \
            "$HOST_UID" "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$vm_elapsed_seconds"
    fi
fi
