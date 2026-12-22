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

MODE=
FLUTTER_TEST_PROFILE=models
RUST_TEST_COMMAND=()
ENGINE_COMPOSITOR_ONLY=0
MEDIA_NOKHWA=0
APPLE_CURSOR_ONLY=0
APPLE_FILE_MODE_ONLY=0
LINUX_RECEIVER_PROFILE=focused
PEER_BUILD_PROFILE=default
SERVICE_ARTIFACT_ONLY=0
CM_DIRECTORY_DOWNLOAD=0
LIFECYCLE_ARTIFACT=
LIFECYCLE_ARTIFACT_SHA256=
LIFECYCLE_COMMIT=
DEV_CHECK_ARCHIVE=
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
if [ "${1:-}" != --debian-systemd-lifecycle ] \
    && [ -n "${VERIFIER_VM_INPUT_ROOT+x}${VERIFIER_VM_RUN_ROOT+x}" ]; then
    echo 'only the Debian lifecycle takes its own input and run roots' >&2
    exit 2
fi
case "$#:${1:-}" in
    1:--queue)
        exec /usr/bin/python3 -I -S "$SCRIPT_DIR/vm-transient-storage.py" queue
        ;;
    1:--linux-ipc-parent-tests)
        MODE=rust-tests
        RUST_TEST_COMMAND=(ipc)
        ;;
    [1-9]:--native-tests|1[0-2]:--native-tests)
        for word in "${@:2}"; do
            [[ "$word" =~ ^(accounts|x11|capture|whiteboard|sound|logind|keys|contexts|focus|screen|cursor)$ ]] \
                || { echo "no such group of native tests: $word" >&2; exit 2; }
        done
        MODE=rust-tests
        RUST_TEST_COMMAND=(native "${@:2}")
        ;;
    1:--pake-timing-tests)
        MODE=rust-tests
        RUST_TEST_COMMAND=(pake)
        ;;
    1:--pake-allocation-tests|1:--pake-backend-default-tests|1:--pake-backend-serial-tests)
        MODE=rust-tests
        RUST_TEST_COMMAND=(pake "--${1#--pake-}")
        RUST_TEST_COMMAND[1]=${RUST_TEST_COMMAND[1]%-tests}
        ;;
    1:--flutter-model-tests)
        MODE=flutter-model-tests
        ;;
    2:--flutter-model-tests)
        [[ "$2" = --frame-queue || "$2" = --direct-address || "$2" = --file-metadata || "$2" = --password-fields || "$2" = --share-rdp || "$2" = --connect-password || "$2" = --credential-dialog || "$2" = --terminal-output || "$2" = --settings-navigation || "$2" = --recording-directory || "$2" = --settings-sidebar || "$2" = --mobile-build-date || "$2" = --cm-duration || "$2" = --desktop-theme || "$2" = --window-dispatch || "$2" = --keyboard-layout || "$2" = --menu-button || "$2" = --help-button || "$2" = --hold-drag || "$2" = --locales || "$2" = --path-labels || "$2" = --setting-checkbox || "$2" = --draggable-divider || "$2" = --list-search || "$2" = --credential-badge || "$2" = --peer-search || "$2" = --tab-selection || "$2" = --connection-page || "$2" = --status-refresh || "$2" = --peer-data || "$2" = --file-progress || "$2" = --file-search || "$2" = --file-columns || "$2" = --screenshot-save || "$2" = --clipboard-keystrokes || "$2" = --floating-position || "$2" = --virtual-joystick || "$2" = --virtual-mouse-buttons || "$2" = --restart-dialog || "$2" = --custom-scale || "$2" = --trackpad-speed || "$2" = --audio-input || "$2" = --reconnect || "$2" = --file-navigation || "$2" = --directory-ordering || "$2" = --modifier-release || "$2" = --auto-disconnect || "$2" = --combo-box || "$2" = --image-quality ]] \
            || { echo 'focused Flutter shard or input/run authority differs' >&2; exit 2; }
        MODE=flutter-model-tests
        FLUTTER_TEST_PROFILE=${2#--}
        ;;
    1:--android-owner-tests)
        MODE=android-owner-tests
        ;;
    1:--debian-maintainer-tests)
        MODE=debian-maintainer-tests
        ;;
    1:--libyuv-port-tests)
        MODE=libyuv-port-tests
        ;;
    1:--media-kernel-tests|2:--media-kernel-tests)
        MODE=media-kernel-tests
        if [ "$#" -eq 2 ]; then
            [ "$2" = --nokhwa ] || { echo 'unknown media workload' >&2; exit 2; }
            MEDIA_NOKHWA=1
        fi
        ;;
    1:--harness-tests)
        MODE=harness-tests
        ;;
    5:--linux-service-receiver-tests|5:--linux-service-superseded-child-tests|5:--linux-service-network-drain-tests|5:--linux-service-authorization-timeout-tests|5:--linux-service-committed-requester-exit-tests|5:--linux-service-startup-tests|5:--linux-service-incumbent-tests|5:--linux-service-collision-tests|5:--linux-service-exclusive-tests|5:--linux-service-desktop-exclusive-tests|5:--linux-service-crash-tests|5:--linux-service-child-crash-tests|5:--linux-service-parent-death-tests|5:--linux-service-handoff-tests|5:--linux-service-stopped-child-tests|5:--linux-service-openrc-tests|5:--linux-service-owner-access-tests)
        [ "$2" = --peer-commit ] && [ "$4" = --peer-manifest-sha256 ] \
            && [[ "$3" =~ ^[0-9a-f]{40}$ ]] && [[ "$5" =~ ^[0-9a-f]{64}$ ]] \
            || { echo 'Linux receiver artifact arguments or overrides differ' >&2; exit 2; }
        MODE=linux-service-receiver-tests
        if [ "$1" = --linux-service-superseded-child-tests ]; then
            LINUX_RECEIVER_PROFILE=superseded-child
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
        elif [ "$1" = --linux-service-owner-access-tests ]; then
            LINUX_RECEIVER_PROFILE=owner-access
        elif [ "$1" = --linux-service-stopped-child-tests ]; then
            LINUX_RECEIVER_PROFILE=stopped-child
        fi
        ANDROID_RUNTIME_PEER_COMMIT=$3
        ANDROID_RUNTIME_PEER_MANIFEST_SHA256=$5
        ;;
    1:--linux-flutter-engine-prepare)
        MODE=linux-flutter-engine-prepare
        ;;
    1:--linux-flutter-engine-build)
        MODE=linux-flutter-engine-build
        ;;
    2:--linux-flutter-engine-prepare)
        [ "$2" = --compositor ] || exit 2
        MODE=linux-flutter-engine-prepare
        ENGINE_COMPOSITOR_ONLY=1
        ;;
    1:--android-peer-build|1:--linux-service-build|1:--linux-service-artifact-build)
        MODE=android-peer-build
        if [ "$1" != --android-peer-build ]; then
            PEER_BUILD_PROFILE=bounded
        fi
        if [ "$1" = --linux-service-artifact-build ]; then
            SERVICE_ARTIFACT_ONLY=1
        fi
        ;;
    1:--cm-file-replay|2:--cm-file-replay)
        MODE=cm-file-replay
        if [ "$#" -eq 2 ]; then
            [ "$2" = --directory-download ] || exit 2
            CM_DIRECTORY_DOWNLOAD=1
        fi
        ;;
    1:--android-emulator-boot)
        MODE=android-emulator-boot
        ;;
    2:--android-emulator-boot)
        [ "$2" = --storage-key-tests ] || exit 2
        MODE=android-emulator-boot
        ANDROID_STORAGE_TESTS=1
        ;;
    1:--android-emulator-app)
        MODE=android-emulator-app
        ;;
    9:--android-emulator-runtime)
        [ "$2" = --artifact-commit ] && [ "$4" = --apk-sha256 ] \
            && [ "$6" = --test-apk-sha256 ] && [ "$8" = --scenario ] \
            || { echo 'invalid Android emulator runtime argument order' >&2; exit 2; }
        { [ "$9" = recents ] || [ "$9" = backup-transfer ]; } \
            || { echo 'this Android replay requires a peer commit and manifest digest' >&2; exit 2; }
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
        MODE=apple-conform
        ;;
    2:--apple-conform)
        [[ "$2" = --cursor-compile || "$2" = --file-mode-compile ]] \
            || { echo 'invalid focused Apple compile arguments or overrides' >&2; exit 2; }
        MODE=apple-conform
        if [ "$2" = --cursor-compile ]; then
            APPLE_CURSOR_ONLY=1
        else
            APPLE_FILE_MODE_ONLY=1
        fi
        ;;
    1:--dart-audit)
        MODE=dart-audit
        ;;
    1:--rust-audit)
        MODE=rust-audit
        ;;
    11:--linux-flutter-app-replay|12:--linux-flutter-app-replay)
        if [ "$#" -eq 12 ]; then
            case "${12}" in
                --installed-settings) FLUTTER_INSTALLED_SETTINGS=1 ;;
                --installed-settings-superseded) FLUTTER_INSTALLED_SETTINGS=2 ;;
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
        MODE=flutter-peer-presentation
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
        MODE=flutter-peer-presentation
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
        echo 'usage: smoke-verifier-vm-authority.sh MODE [ARGUMENTS]; scripts/README.md explains the modes:' >&2
        /usr/bin/grep -E '^    [^ ]+:--[^ ]+\)$' "$SCRIPT_DIR/smoke-verifier-vm-authority.sh" | /usr/bin/grep -oE -- '--[a-z0-9-]+' \
            | /usr/bin/sort -u >&2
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
readonly RUST_TEST_COMMAND
readonly FLUTTER_APP_ENGINE_COMMIT FLUTTER_APP_ENGINE_ARCHIVE_SHA256 FLUTTER_APP_ENGINE_MANIFEST_SHA256
if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ] || [ "$FLUTTER_APP_REPLAY" -eq 1 ]; then
    [[ "$FLUTTER_APP_ENGINE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        && [[ "$FLUTTER_APP_ENGINE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        && [[ "$FLUTTER_APP_ENGINE_MANIFEST_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || { echo 'Linux Flutter app requires independent engine identities' >&2; exit 2; }
fi
readonly MODE LIFECYCLE_ARTIFACT LIFECYCLE_ARTIFACT_SHA256 LIFECYCLE_COMMIT \
    DEV_CHECK_ARCHIVE FLUTTER_APP_BUILD_ONLY ANDROID_RUNTIME_ARTIFACT_COMMIT \
    ANDROID_RUNTIME_APK_SHA256 ANDROID_RUNTIME_SCENARIO \
    ANDROID_RUNTIME_PEER_COMMIT ANDROID_RUNTIME_PEER_MANIFEST_SHA256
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
readonly RUST_TEST_ARCHIVE="$ONLINE_INPUTS/rust-${RUST_VERSION}.tar.xz"
readonly FLUTTER_ARCHIVE="$ONLINE_INPUTS/flutter-${FLUTTER_VERSION}.tar.xz"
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
SEALED_INPUT_ROOT=$ONLINE_INPUTS
if [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ] \
   || [ "$MODE" = android-emulator-runtime ]; then
    SEALED_INPUT_ROOT=$PROJECT_STORAGE/online
fi
readonly SEALED_INPUT_ROOT
readonly OUTER_SOURCE="$SCRIPT_DIR/smoke-verifier-vm-authority.sh"
readonly GUEST_SCRIPT="$SCRIPT_DIR/smoke-verifier-vm-authority-guest.sh"
readonly ANDROID_PEER_ARTIFACT_SOURCE="$SCRIPT_DIR/android-peer-artifact.py"
readonly LINUX_FLUTTER_ARTIFACT_SOURCE="$SCRIPT_DIR/linux-flutter-artifact.py"
readonly DEBIAN_PACKAGE_AUTHORITY_SOURCE="$SCRIPT_DIR/verify-debian-package-authority.py"
readonly DEV_CHECK_DOCKERFILE_SOURCE="$SCRIPT_DIR/Dockerfile.devcheck"
readonly ANDROID_EMULATOR_OBSERVER_DEPENDENCIES="$SCRIPT_DIR/android-emulator-frame-observer-dependencies.tsv"
readonly ARTIFACT_RESULT_PUBLISHER_SOURCE="$SCRIPT_DIR/publish-artifact-result.py"
readonly ANDROID_ARTIFACT_DESTINATION=android-x86_64-test
readonly BASE_METADATA_SOURCE="$SCRIPT_DIR/verifier-vm-base-metadata.sh"
readonly MEDIA_BOOT_SOURCE="$SCRIPT_DIR/verifier-media-boot.py"
readonly MEDIA_GUEST_SOURCE="$SCRIPT_DIR/verifier-media-guest.py"
readonly MEDIA_KERNEL_PACKAGE="$PROJECT_STORAGE/online/candidates/verifier-media-kernel/linux-image-6.1.0-50-amd64_6.1.176-1_amd64.deb"
readonly BOOT_DERIVER="$SCRIPT_DIR/derive-verifier-vm-boot-assets.sh"
readonly CAPTURE_HELPER="$SCRIPT_DIR/bounded-unix-stream-capture.py"
readonly CLEANUP_HELPER="$SCRIPT_DIR/verify-private-tree-closure.py"
readonly PIN_SOURCE="$SCRIPT_DIR/pins.env"
readonly ENGINE_GRAPH_ROOT="$PROJECT_STORAGE/online/candidates/flutter-engine-$FLUTTER_VERSION/flutter-linux-engine-graph"
readonly ENGINE_METADATA_ROOT="$PROJECT_STORAGE/online/candidates/flutter-engine-$FLUTTER_VERSION/flutter-linux-engine-git-metadata"
readonly ENGINE_SYSROOTS_ROOT="$PROJECT_STORAGE/online/candidates/flutter-engine-$FLUTTER_VERSION/flutter-linux-engine-sysroots"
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
elif [ "$MODE" = rust-tests ]; then
    case "${RUST_TEST_COMMAND[0]}" in
        native) VM_TIMEOUT_SECONDS=2400; OVERLAY_SIZE=40G; VM_MEMORY=6144 ;;
        pake) VM_TIMEOUT_SECONDS=1200; OVERLAY_SIZE=8G; VM_MEMORY=4096 ;;
        *) VM_TIMEOUT_SECONDS=300; OVERLAY_SIZE=8G; VM_MEMORY=2048 ;;
    esac
    readonly VM_TIMEOUT_SECONDS OVERLAY_SIZE VM_MEMORY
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
elif [ "$MODE" = harness-tests ]; then
    readonly VM_TIMEOUT_SECONDS=420
    readonly OVERLAY_SIZE=6G
    readonly VM_MEMORY=2048
elif [ "$MODE" = linux-service-receiver-tests ]; then
    if [ "$LINUX_RECEIVER_PROFILE" = notification-failure ]; then
        readonly VM_TIMEOUT_SECONDS=780
    else
        readonly VM_TIMEOUT_SECONDS=300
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
        # The compiler alone takes more than eight minutes beside three other VMs.
        readonly VM_TIMEOUT_SECONDS=1500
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
FLUTTER_APP_TREE=
FLUTTER_APP_ENGINE_ROOT=
FLUTTER_APP_ENGINE_ID=
FLUTTER_APP_ENGINE_FD=
FLUTTER_APP_ENGINE_CONTEXT=
ANDROID_ARTIFACT_PENDING=
ANDROID_ARTIFACT_SHA256=
ANDROID_ARTIFACT_INPUT_ROOT=
ANDROID_ARTIFACT_INPUT_ID=
ANDROID_RUNTIME_ARTIFACT_TREE=
ANDROID_PEER_INPUT_FD=
ANDROID_PEER_INPUT_ROOT=
ANDROID_PEER_SHARE_ROOT=
ANDROID_PEER_SHARE_ID=
ANDROID_PEER_INPUT_ID=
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
        for path in "$root"/*; do
            [ -f "$path" ] && [ ! -L "$path" ] \
                && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$path")" = "$HOST_UID:$HOST_GID:400:1" ] \
                || fail "engine candidate file authority differs: $path"
        done
        [ -z "$(/usr/bin/find "$root" -mindepth 1 -maxdepth 1 -name '.*' -print -quit)" ] \
            || fail "hidden engine candidate entry: $root"
    done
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
        files+=("$file")
    done
    git_closed -C "$REPO_ROOT" diff --quiet "$ANDROID_RUNTIME_PEER_COMMIT" HEAD -- \
        src libs Cargo.toml Cargo.lock build.rs .cargo examples/probe_client.rs examples/smoke_readiness.rs \
        res/rustdesk.service res/com.carriez.RustDesk.policy \
        || fail 'Linux receiver production sources differ from the retained binary source'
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
        done
        [ -z "$(/usr/bin/findmnt -rn -o TARGET --submounts "$previous")" ] \
            || fail 'Debian upgrade baseline contains a descendant mount'
        for file in "$previous/linux-x86_64-flutter-app/app-manifest.json" \
            "$previous/linux-x86_64-flutter-app/bundle/lib/librustdesk.so"; do
            [ -f "$file" ] && [ ! -L "$file" ] \
                && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$file")" = "$HOST_UID:$HOST_GID:400:1" ] \
                || fail 'Debian upgrade baseline file authority differs'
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
        done
    fi
    git_closed -C "$REPO_ROOT" diff --quiet "$FLUTTER_APP_COMMIT" HEAD -- "${app_sources[@]}" \
        || fail 'installed settings app production sources differ from the current source'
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
    done
    [ "$(/usr/bin/stat -c '%s' -- "$probe_root/probe_client")" = "$INSTALLED_SETTINGS_PROBE_SIZE" ] \
        && [ "$(/usr/bin/stat -c '%s' -- "$probe_root/peer-manifest.json")" -le 8192 ] \
        || fail 'installed settings probe input size differs'
    verify_sha256 "$probe_root/probe_client" "$INSTALLED_SETTINGS_PROBE_SHA256"
    verify_sha256 "$probe_root/peer-manifest.json" "$INSTALLED_SETTINGS_PROBE_MANIFEST_SHA256"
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

[ -f "$BASE_METADATA_SOURCE" ] && [ ! -L "$BASE_METADATA_SOURCE" ] \
    || fail 'Debian verifier-VM base admission source is absent or ambiguous'
source "$BASE_METADATA_SOURCE"

android_emulator_runtime_input_inventory() {
    android_emulator_observer_dependency_inventory
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
        [ -f "$PA_RUNTIME_CANDIDATE" ] && [ ! -L "$PA_RUNTIME_CANDIDATE" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$PA_RUNTIME_CANDIDATE")" = \
                 "$HOST_UID:$HOST_GID:400:1:$PA_RUNTIME_CANDIDATE_ARCHIVE_SIZE" ] \
            || fail 'Android peer PulseAudio candidate metadata differs'
        verify_sha256 "$PA_RUNTIME_CANDIDATE" "$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256"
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
        records=$((records + 1))
    done <"$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES"
    [ "$records:$jars:$protoc" = 32:31:1 ]
}

android_peer_runtime_inventory() {
    local name path size
    for name in rustdesk seed_password probe_client smoke_readiness \
        flutter-peer-source-x11 smoke-bind-loopback.so smoke-server-launcher peer-manifest.json; do
        path="$ANDROID_PEER_INPUT_ROOT/$name"
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$path")" = "$HOST_UID:$HOST_GID:400:1" ] \
            || return 1
        size=$(/usr/bin/stat -c '%s' -- "$path") || return 1
        [ "$size" -ge 1 ] && [ "$size" -le 536870912 ] || return 1
        [ "$name" != peer-manifest.json ] || [ "$size" -le 8192 ] || return 1
    done
}

linux_flutter_engine_inventory() {
    local path
    [ -d "$FLUTTER_APP_ENGINE_ROOT" ] && [ ! -L "$FLUTTER_APP_ENGINE_ROOT" ] \
        && [ "$(/usr/bin/readlink -f -- "$FLUTTER_APP_ENGINE_ROOT")" = "$FLUTTER_APP_ENGINE_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$FLUTTER_APP_ENGINE_ROOT")" = "$FLUTTER_APP_ENGINE_ID:$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/find "$FLUTTER_APP_ENGINE_ROOT" -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C /usr/bin/sort)" = \
             $'flutter-linux-engine.tar\nflutter-linux-engine.tar.sha256' ] || return 1
    for path in "$FLUTTER_APP_ENGINE_ROOT/flutter-linux-engine.tar" "$FLUTTER_APP_ENGINE_ROOT/flutter-linux-engine.tar.sha256"; do
        [ -f "$path" ] && [ ! -L "$path" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$path")" = "$HOST_UID:$HOST_GID:400:1" ] \
            && [ "$(/usr/bin/stat -c '%s' -- "$path")" -le 536870912 ] || return 1
        if [ "${path##*/}" = flutter-linux-engine.tar.sha256 ]; then
            [ "$(/usr/bin/stat -c '%s' -- "$path")" -le 256 ] || return 1
        fi
    done
}

linux_flutter_app_inventory() {
    local path kind count=0 files=0 directories=0 bytes=0 size
    [ "$(/usr/bin/find "$FLUTTER_APP_INPUT_PARENT" -mindepth 1 -maxdepth 1 -printf '%f\n')" = linux-x86_64-flutter-app ] \
        || return 1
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
                ;;
            *) return 1 ;;
        esac
    done < <(/usr/bin/find "$FLUTTER_APP_INPUT_ROOT" -xdev -print0 | LC_ALL=C /usr/bin/sort -z)
    [ "$files" -ge 8 ] && [ "$directories" -ge 4 ]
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

cm_pa_input_inventory() {
    local name size digest url extra count=0 file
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
}
# Only the main checkout publishes the shared boot cache, and it runs alone while it does.
if [ "$REPO_ROOT" = "$MAIN_CHECKOUT" ] && [ ! -d "$INPUT_ROOT/direct-boot-${VERIFIER_VM_KERNEL_RELEASE}" ]; then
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
debian_maintainer_sources=()
if [ "$MODE" = debian-maintainer-tests ]; then
    debian_maintainer_sources=("$SCRIPT_DIR/test-debian-maintainer-native.py"
        "$REPO_ROOT/res/DEBIAN/preinst" "$REPO_ROOT/res/DEBIAN/postinst"
        "$REPO_ROOT/res/DEBIAN/prerm" "$REPO_ROOT/res/DEBIAN/postrm"
        "$REPO_ROOT/res/rustdesk.init" "$REPO_ROOT/res/rustdesk.service")
fi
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
fi
if [ "$MODE" = libyuv-port-tests ]; then
    libyuv_sources=("$SCRIPT_DIR/test-libyuv-port.py" "$SCRIPT_DIR/test-libyuv-port.cc"
        "$REPO_ROOT/libs/scrap/build.rs" "$REPO_ROOT/res/vcpkg/libyuv/"*)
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
canonical_base_before=
readonly BASE="$INPUT_ROOT/$IMAGE_NAME"
readonly BOOT_ROOT="$INPUT_ROOT/direct-boot-${VERIFIER_VM_KERNEL_RELEASE}"
readonly KERNEL="$BOOT_ROOT/vmlinuz"
readonly INITRD="$BOOT_ROOT/initrd.img"
if [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
    [ "$HOST_UID:$HOST_GID" = 1000:1000 ] || fail 'engine candidate consumer requires UID/GID 1000'
    case "$SHA256_FLUTTER_ENGINE_GRAPH_MANIFEST:$SHA256_FLUTTER_ENGINE_GIT_METADATA_MANIFEST:$SHA256_FLUTTER_ENGINE_SYSROOTS_MANIFEST" in
        *"$SHA_PENDING"*) fail 'the engine sources of this Flutter version are not acquired or not pinned yet: run scripts/online-fetch.sh --maintenance-stage-flutter-engine-sources and record its values in scripts/pins.env' ;;
    esac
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
    engine_prepare_input_inventory >/dev/null \
        || fail 'cannot inventory engine preparation inputs'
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
if [ "$MODE" = rust-tests ]; then
    [ -d "$ONLINE_INPUTS" ] && [ ! -L "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/readlink -f -- "$ONLINE_INPUTS")" = "$ONLINE_INPUTS" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_INPUTS")" = \
             "$HOST_UID:$HOST_GID:700" ] \
        || fail 'sealed focused-test input root metadata differs'
    focused_input_files=(
        "$CARGO_VENDOR_CONFIG:$SIZE_CARGO_VENDOR_CONFIG:$SHA256_CARGO_VENDOR_CONFIG"
        "$DEV_CHECK_IMAGE_ARCHIVE:$SIZE_DEV_CHECK_IMAGE_ARCHIVE:$SHA256_DEV_CHECK_IMAGE_ARCHIVE"
        "$VIRTIOFSD_PACKAGE:$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE:$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    )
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
    [ -d "$CARGO_VENDOR_ROOT" ] && [ ! -L "$CARGO_VENDOR_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$CARGO_VENDOR_ROOT")" = "$HOST_UID:$HOST_GID:500" ] \
        || fail 'sealed Cargo vendor root metadata differs'
    if [ "${RUST_TEST_COMMAND[0]}" = native ]; then
        [ -f "$PA_RUNTIME_CANDIDATE" ] && [ ! -L "$PA_RUNTIME_CANDIDATE" ] || fail 'the sound server is not prepared'
        verify_sha256 "$PA_RUNTIME_CANDIDATE" "$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256"
        engine_xvfb_input_inventory >/dev/null || fail 'the X server is not prepared'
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
    flutter_inputs=(
        "$FLUTTER_ARCHIVE:$SIZE_FLUTTER_LINUX:$SHA256_FLUTTER_LINUX"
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
    [ -d "$PUB_CACHE_ROOT" ] && [ ! -L "$PUB_CACHE_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$PUB_CACHE_ROOT")" = \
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
    [ "${#ANDROID_OWNER_KOTLIN_JARS[@]}" -eq 7 ] \
        || fail 'focused Android owner-state Kotlin compiler closure differs'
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
    for input in \
        "$RUST_TEST_ARCHIVE:$SIZE_RUST_1_75:$SHA256_RUST_1_75" \
        "$FLUTTER_ARCHIVE:$SIZE_FLUTTER_LINUX:$SHA256_FLUTTER_LINUX" \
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
    [ -d "$PUB_CACHE_ROOT" ] && [ ! -L "$PUB_CACHE_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$PUB_CACHE_ROOT")" = \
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
ANDROID_EMULATOR_OBSERVER_DEPENDENCIES_SHA256="$(/usr/bin/sha256sum \
    "$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES" | /usr/bin/awk '{ print $1 }')" \
    || fail 'cannot digest the Android frame-observer dependency manifest'
[[ "$ANDROID_EMULATOR_OBSERVER_DEPENDENCIES_SHA256" =~ ^[0-9a-f]{64}$ ]] \
    || fail 'Android frame-observer dependency manifest digest is malformed'
readonly ANDROID_EMULATOR_OBSERVER_DEPENDENCIES_SHA256
[ "$VM_WRITES_INPUTS" -eq 1 ] || [ -d "$BOOT_ROOT" ] \
    || fail 'there is no boot cache for this kernel; a run from the main checkout makes it'
VERIFIER_VM_INPUT_ROOT="$INPUT_ROOT" \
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
    linux_flutter_engine_inventory >/dev/null || fail 'selected engine inventory differs'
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
        --arg framework "$FLUTTER_FRAMEWORK_REVISION" --arg patch "$engine_patch" \
        --arg sdk "$SHA256_FLUTTER_LINUX" \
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
        linux_flutter_app_inventory >/dev/null || fail 'Linux app input inventory is unsafe'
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
    'flutter_archive': 'SHA256_FLUTTER_LINUX',
    'flutter_tools_lock': 'SHA256_FLUTTER_TOOLS_LOCK',
    'flutter_project_lock': 'SHA256_FLUTTER_PROJECT_LOCK',
    'llvm_archive': 'SHA256_LLVM_15_0_6',
    'frb_codegen': 'SHA256_FLUTTER_PEER_FRB_CODEGEN',
    'vendor_closure': 'SHA256_CARGO_VENDOR_CLOSURE_V1',
    'vendor_config': 'SHA256_CARGO_VENDOR_CONFIG',
    'vcpkg_closure': 'SHA256_FLUTTER_PEER_VCPKG_X64_LINUX_CLOSURE_V1',
    'pub_cache_closure': 'SHA256_PUB_CACHE_CLOSURE_V1',
}
context = {
    'source_commit': sys.argv[2], 'source_tree': sys.argv[3],
    'builder_config': pin('DEB_BUILDER_CONFIG_ID'),
    'build_recipe_sha256': sys.argv[4],
    'rust_toolchain': pin('RUST_VERSION') + '.0-x86_64-unknown-linux-gnu',
    'flutter_version': pin('FLUTTER_VERSION'),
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
        "$FLUTTER_APP_RECIPE_SHA256" "$RUST_VERSION" "$FLUTTER_VERSION" "$SOURCE_DATE_EPOCH_PIN" "$FLUTTER_APP_ENGINE_CONTEXT" \
        "$SHA256_RUST_1_75" "$SHA256_FLUTTER_LINUX" "$SHA256_FLUTTER_TOOLS_LOCK" \
        "$SHA256_FLUTTER_PROJECT_LOCK" "$SHA256_LLVM_15_0_6" "$SHA256_FLUTTER_PEER_FRB_CODEGEN" \
        "$SHA256_CARGO_VENDOR_CLOSURE_V1" "$SHA256_CARGO_VENDOR_CONFIG" \
        "$SHA256_FLUTTER_PEER_VCPKG_X64_LINUX_CLOSURE_V1" "$SHA256_PUB_CACHE_CLOSURE_V1")"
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
    android_peer_runtime_inventory >/dev/null \
        || fail 'cannot inventory the Android peer capsule'
    [ "$(/usr/bin/sha256sum "$ANDROID_PEER_INPUT_ROOT/peer-manifest.json" | /usr/bin/awk '{print $1}')" = \
      "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" ] \
        || fail 'Android peer manifest digest differs'
    exec {ANDROID_PEER_INPUT_FD}<"$ANDROID_PEER_INPUT_ROOT" \
        || fail 'cannot retain the Android peer capsule'
    [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ANDROID_PEER_INPUT_FD")" = "$ANDROID_PEER_INPUT_ID" ] \
        || fail 'retained Android peer capsule identity differs'
fi
if [ "$FLUTTER_INSTALLED_SETTINGS" -ne 0 ]; then
    installed_settings_input_inventory >/dev/null \
        || fail 'cannot capture installed settings inputs'
fi
if [ "$MODE" = linux-service-receiver-tests ]; then
    linux_receiver_input_inventory >/dev/null \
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
readonly APPLE_SOURCE_ARCHIVE=$VM_TRANSIENT/apple-source.tar
readonly FLUTTER_SOURCE_ARCHIVE=$VM_TRANSIENT/flutter-source.tar
readonly ANDROID_OWNER_SOURCE_ARCHIVE=$VM_TRANSIENT/android-owner-source.tar
readonly ANDROID_EMULATOR_SOURCE_ARCHIVE=$VM_TRANSIENT/android-emulator-source.tar
readonly FLUTTER_PEER_SOURCE_ARCHIVE=$VM_TRANSIENT/flutter-peer-source.tar
readonly DART_SOURCE_ARCHIVE=$VM_TRANSIENT/dart-source.tar
readonly RUST_AUDIT_SOURCE_ARCHIVE=$VM_TRANSIENT/rust-audit-source.tar
readonly VIRTIOFS_SOCKET=$RUN/vfs-input.sock
readonly VIRTIOFSD_LOG=$RUN/virtiofsd-input.log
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

if [ "$MODE" = android-emulator-runtime ]; then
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

base_before="$(/usr/bin/sha512sum "$BASE")"
docker_before="$(/usr/bin/sha256sum "$DOCKER_BUNDLE")"
git_package_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$GIT_PACKAGE"):$(/usr/bin/sha256sum "$GIT_PACKAGE")"
boot_root_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$BOOT_ROOT")"
kernel_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$KERNEL"):$(/usr/bin/sha256sum "$KERNEL")"
initrd_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$INITRD"):$(/usr/bin/sha256sum "$INITRD")"
if [ "$MODE" = cm-file-replay ]; then
    cm_pa_input_inventory >/dev/null || fail 'CM PulseAudio product-pair inputs differ'
elif [ "$MODE" = android-emulator-runtime ]; then
    android_emulator_runtime_input_inventory >/dev/null || fail 'Android runtime inputs differ'
fi
capture_listeners >"$LISTENERS_BEFORE"
report_listener_delta before ''
LISTENER_BASELINE_RECORDED=1
vm_source_command /usr/bin/qemu-img create -q -f qcow2 -F qcow2 -b "$BASE" "$OVERLAY" "$OVERLAY_SIZE"
[ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$OVERLAY")" = "$HOST_UID:$HOST_GID:600:1" ] \
    || fail 'pass-private overlay metadata differs'

if [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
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
elif [ "$MODE" = rust-tests ]; then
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

# The guest reads the files of the commit. They go into its medium straight from here, because the workspace may hold
# only a few hundred files.
git_closed -C "$REPO_ROOT" ls-files -z | /usr/bin/python3 -I -S -c '
import sys
for name in sys.stdin.read().split("\0")[:-1]:
    if "=" in name or "\\" in name or "\n" in name:
        sys.exit(f"xorriso cannot take this name: {name}")
    print(f"repo/{name}={sys.argv[1]}/{name}")
' "$REPO_ROOT" >"$VM_TRANSIENT/repo-files" || fail 'cannot list the files of the commit'
payload_identity=()
lifecycle_payload_grafts=()
if [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
    payload_identity=(-uid 1000 -gid 1000)
    lifecycle_payload_grafts=(
        "devcheck.docker.tar.gz=$DEV_CHECK_IMAGE_ARCHIVE"
        "xvfb-debs=$ONLINE_INPUTS/xvfb-debs"
    )
elif [ "$MODE" = debian-systemd-lifecycle ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=(
        "devcheck.docker.tar.gz=$DEV_CHECK_ARCHIVE"
        "artifact/rustdesk-x86_64.deb=$LIFECYCLE_ARTIFACT"
    )
elif [ "$MODE" = rust-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("source.tar=$RUST_TEST_SOURCE_ARCHIVE")
    if [ "${RUST_TEST_COMMAND[0]}" = native ]; then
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
elif [ "$MODE" = harness-tests ]; then
    payload_identity=(-uid 4000 -gid 4000)
elif [ "$MODE" = linux-service-receiver-tests ]; then
    payload_identity=(-uid 1000 -gid 1000)
    lifecycle_payload_grafts=(
        "devcheck.docker.tar.gz=$DEV_CHECK_IMAGE_ARCHIVE"
        "polkit-runtime-candidate.tar.gz=$PROJECT_STORAGE/online/candidates/polkit-runtime/polkit-runtime-candidate.tar.gz"
        "receiver/rustdesk=$ANDROID_PEER_INPUT_ROOT/rustdesk"
        "receiver/probe_client=$ANDROID_PEER_INPUT_ROOT/probe_client"
        "receiver/smoke_readiness=$ANDROID_PEER_INPUT_ROOT/smoke_readiness"
        "receiver/peer-manifest.json=$ANDROID_PEER_INPUT_ROOT/peer-manifest.json"
        "xvfb-debs=$ONLINE_INPUTS/xvfb-debs"
    )
elif [ "$MODE" = cm-file-replay ]; then
    payload_identity=(-uid 4000 -gid 4000)
    lifecycle_payload_grafts=("source.tar=$ANDROID_EMULATOR_SOURCE_ARCHIVE")
    if [ "$CM_DIRECTORY_DOWNLOAD" -eq 0 ]; then
    lifecycle_payload_grafts+=(
        "pa-runtime-candidate.tar.gz=$PA_RUNTIME_CANDIDATE"
        "xvfb-debs=$ONLINE_INPUTS/xvfb-debs"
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
        lifecycle_payload_grafts+=(
            "settings-probe/probe_client=$ANDROID_PEER_STATE_ROOT/$INSTALLED_SETTINGS_PROBE_COMMIT/linux-x86_64-peer/probe_client"
            "settings-probe/peer-manifest.json=$ANDROID_PEER_STATE_ROOT/$INSTALLED_SETTINGS_PROBE_COMMIT/linux-x86_64-peer/peer-manifest.json"
            "polkit-runtime-candidate.tar.gz=$PROJECT_STORAGE/online/candidates/polkit-runtime/polkit-runtime-candidate.tar.gz"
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
            "media/devcheck.docker.tar.gz=$DEV_CHECK_IMAGE_ARCHIVE"
            "media/cargo-vendor=$CARGO_VENDOR_ROOT"
            "media/cargo-vendor-config.toml=$CARGO_VENDOR_CONFIG"
        )
    fi
fi
vm_iso_command /usr/bin/xorriso -as mkisofs -quiet -iso-level 3 -volid RD_VERIFIER_INPUTS \
    -joliet -rock -dir-mode 0555 "${payload_identity[@]}" -graft-points -path-list "$VM_TRANSIENT/repo-files" -output "$PAYLOAD" \
    "guest.sh=$GUEST_SCRIPT" \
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
elif [ "$MODE" = libyuv-port-tests ]; then
    guest_invocation+=" --$MODE"
elif [ "$MODE" = debian-maintainer-tests ]; then
    guest_invocation+=' --debian-maintainer-tests'
elif [ "$MODE" = harness-tests ]; then
    guest_invocation+=" --harness-tests"
elif [ "$MODE" = linux-service-receiver-tests ]; then
    linux_receiver_guest_flag=--linux-service-receiver-tests
    if [ "$LINUX_RECEIVER_PROFILE" = superseded-child ]; then
        linux_receiver_guest_flag=--linux-service-superseded-child-tests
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
    elif [ "$LINUX_RECEIVER_PROFILE" = owner-access ]; then
        linux_receiver_guest_flag=--linux-service-owner-access-tests
    elif [ "$LINUX_RECEIVER_PROFILE" = stopped-child ]; then
        linux_receiver_guest_flag=--linux-service-stopped-child-tests
    fi
    guest_invocation+=" $linux_receiver_guest_flag $ANDROID_RUNTIME_PEER_COMMIT $ANDROID_RUNTIME_PEER_TREE $ANDROID_RUNTIME_PEER_MANIFEST_SHA256 $FOCUSED_TEST_COMMIT"
elif [ "$MODE" = rust-tests ]; then
    guest_invocation+=" --rust-tests /mnt/rustdesk-verifier-inputs/source.tar $RUST_TEST_SOURCE_COMMIT $RUST_TEST_SOURCE_TREE $RUST_TEST_SOURCE_ARCHIVE_SHA256 ${RUST_TEST_COMMAND[*]}"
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
    if [ "$SERVICE_ARTIFACT_ONLY" -eq 1 ]; then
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
            guest_invocation+=' --installed-settings-superseded'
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
if [ "$MODE" = rust-tests ] || [ "$MODE" = apple-conform ] || [ "$MODE" = flutter-model-tests ] || [ "$MODE" = android-owner-tests ] || [ "$MODE" = android-peer-build ] || [ "$MODE" = cm-file-replay ] || [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ] || [ "$MODE" = android-emulator-runtime ] || [ "$MODE" = flutter-peer-presentation ] || [ "$MODE" = rust-audit ]; then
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
if [ "$MODE" = android-emulator-runtime ]; then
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
# The guest says how its workload ended. A test that fails ends the workload.
/usr/bin/grep -q 'VERIFIER_VM_CLOUD_INIT=pass' "$SERIAL_LOG" \
    || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail "the guest did not finish; its complete output is $OUTPUT_ARCHIVE"; }
if /usr/bin/grep -Eq 'Buffer I/O error on dev vda|I/O error, dev vda|EXT4-fs.*(I/O error|Aborting journal|Remounting filesystem read-only)' "$SERIAL_LOG"; then
    fail 'the disk of the guest failed; its results do not count'
fi

# Every run reads these files.
[ "$(/usr/bin/sha512sum "$BASE")" = "$base_before" ] \
    || fail 'read-only Debian base changed'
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

# A build prints one line that names the directory and the digest of what it has prepared.
prepared() {
    local -a lines=()
    mapfile -t lines < <(/usr/bin/tr -d '\r' <"$SERIAL_LOG" | /usr/bin/grep -Eo "$1" || true)
    [ "${#lines[@]}" -eq 1 ] && [[ "${lines[0]}" =~ $1 ]] \
        || { /usr/bin/tail -n 240 "$SERIAL_LOG" >&2; fail 'the build named no result, or more than one'; }
}
if [ "$MODE" = android-emulator-app ]; then
    prepared 'ANDROID_EMULATOR_ARTIFACT_PREPARED=pass pending=([.]android-x86_64-test-output-pending-[0-9a-f]{64}) destination=android-x86_64-test apk_sha256=([0-9a-f]{64}) test_sha256=([0-9a-f]{64}) '
    ANDROID_ARTIFACT_PENDING=${BASH_REMATCH[1]}
    ANDROID_ARTIFACT_SHA256=${BASH_REMATCH[2]}
    ANDROID_TEST_APK_SHA256=${BASH_REMATCH[3]}
    publish_android_runtime_artifact
elif [ "$MODE" = android-peer-build ]; then
    prepared "ANDROID_PEER_ARTIFACT_PREPARED=pass commit=$ANDROID_EMULATOR_SOURCE_COMMIT tree=$ANDROID_EMULATOR_SOURCE_TREE pending=([.]android-peer-pending-[0-9a-f]{64}) manifest_sha256=([0-9a-f]{64}) "
    ANDROID_ARTIFACT_PENDING=${BASH_REMATCH[1]}
    ANDROID_ARTIFACT_SHA256=${BASH_REMATCH[2]}
    publish_android_peer_artifact
elif [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
    prepared "LINUX_FLUTTER_APP_PREPARED=pass commit=$FLUTTER_PEER_SOURCE_COMMIT tree=$FLUTTER_PEER_SOURCE_TREE pending=([.]linux-flutter-pending-[0-9a-f]{64}) manifest_sha256=([0-9a-f]{64}) "
    FLUTTER_APP_PENDING=${BASH_REMATCH[1]}
    FLUTTER_APP_MANIFEST_SHA256=${BASH_REMATCH[2]}
    publish_linux_flutter_app_artifact
elif [ "$MODE" = linux-flutter-engine-build ]; then
    prepared "FLUTTER_ENGINE_ARTIFACT_PREPARED=pass commit=$FOCUSED_TEST_COMMIT tree=$FOCUSED_TEST_TREE pending=([.]flutter-engine-output-pending-[0-9a-f]{64}) sha256=([0-9a-f]{64}) "
    ENGINE_ARTIFACT_PENDING=${BASH_REMATCH[1]}
    ENGINE_ARTIFACT_SHA256=${BASH_REMATCH[2]}
    [ "$(/usr/bin/stat -c '%d:%i:%u:%g:%a' -- "$ARTIFACT_OUTPUT_PARENT")" = \
      "$ARTIFACT_OUTPUT_PARENT_ID:$HOST_UID:$HOST_GID:700" ] \
        && [ "$(/usr/bin/stat -Lc '%d:%i' -- "/proc/$$/fd/$ARTIFACT_OUTPUT_FD")" = "$ARTIFACT_OUTPUT_PARENT_ID" ] \
        || fail 'engine artifact output authority changed'
    pending_path="$ARTIFACT_OUTPUT_PARENT/$ENGINE_ARTIFACT_PENDING"
    [ -d "$pending_path" ] && [ ! -L "$pending_path" ] \
        && [ "$(/usr/bin/sha256sum "$pending_path/flutter-linux-engine.tar" | /usr/bin/awk '{print $1}')" = "$ENGINE_ARTIFACT_SHA256" ] \
        || fail 'engine artifact differs from the one that the build named'
    /usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C /usr/bin/python3 -I -S \
        "$ARTIFACT_RESULT_PUBLISHER_SOURCE" --commit --artifact-kind flutter-linux-engine \
        --output-parent "$ARTIFACT_OUTPUT_PARENT" --output-parent-identity "$ARTIFACT_OUTPUT_PARENT_ID" \
        --pending "$ENGINE_ARTIFACT_PENDING" --pending-identity "$(/usr/bin/stat -c '%d:%i' -- "$pending_path")" \
        --destination linux-x86_64-engine \
        || fail 'engine artifact could not be published'
    ARTIFACT_PUBLISHED=1
fi
RUN_COMPLETE=1
/usr/bin/tail -n 60 "$OUTPUT_ARCHIVE"
printf 'VM_RUN=pass mode="%s" seconds=%s output=%s\n' "$*" "$vm_elapsed_seconds" "$OUTPUT_ARCHIVE"
