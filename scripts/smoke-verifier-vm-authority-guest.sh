#!/usr/bin/env bash
set -euo pipefail
umask 077

FLUTTER_APP_BUILD_ONLY=0
FLUTTER_APP_BUILD_CONTEXT=
FLUTTER_APP_REPLAY=0
ENGINE_COMPOSITOR_ONLY=0
FLUTTER_INSTALLED_SETTINGS=0
FLUTTER_VIEWER_SUSPEND=0
FLUTTER_CLIPBOARD_TEXT=0
FLUTTER_KEYBOARD_INPUT=0
FLUTTER_MOUSE_INPUT=0
FLUTTER_SCREENSHOT_SAVE=0
FLUTTER_RECORDING_DIRECTORY=0
FLUTTER_VIEW_SCALING=0
FLUTTER_SESSION_CLOSE=0
FLUTTER_MONITOR_SWITCH=0
FLUTTER_RECENT_SEARCH=0
FLUTTER_ACCOUNT_STORES=0
FLUTTER_NATIVE_COMPONENTS=0
FLUTTER_IMAGE_QUALITY=0
FLUTTER_QUALITY_RESTART=0
FLUTTER_IMAGE_QUALITY_SAVE_FAILURE=0
FLUTTER_AUDIO_MUTE=0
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
FLUTTER_APP_TREE=
FLUTTER_APP_RECIPE_SHA256=
FLUTTER_APP_MANIFEST_SHA256=
FLUTTER_APP_ENGINE_CONTEXT=
FLUTTER_TEST_PROFILE=models
RUST_TEST_COMMAND=()
ANDROID_STORAGE_TESTS=0
APPLE_CURSOR_ONLY=0
APPLE_FILE_MODE_ONLY=0
LINUX_RECEIVER_PROFILE=focused
PEER_BUILD_PROFILE=default
SERVICE_ARTIFACT_ONLY=0
CM_DIRECTORY_DOWNLOAD=0
case "$#:${8:-}" in
    8:--libyuv-port-tests)
        MODE=libyuv-port-tests
        ;;
    8:--debian-maintainer-tests)
        MODE=debian-maintainer-tests
        ;;
    8:--harness-tests)
        MODE=harness-tests
        ;;
    12:--linux-service-receiver-tests|12:--linux-service-superseded-child-tests|12:--linux-service-network-drain-tests|12:--linux-service-authorization-timeout-tests|12:--linux-service-committed-requester-exit-tests|12:--linux-service-startup-tests|12:--linux-service-incumbent-tests|12:--linux-service-collision-tests|12:--linux-service-exclusive-tests|12:--linux-service-desktop-exclusive-tests|12:--linux-service-crash-tests|12:--linux-service-child-crash-tests|12:--linux-service-parent-death-tests|12:--linux-service-handoff-tests|12:--linux-service-stopped-child-tests|12:--linux-service-openrc-tests|12:--linux-service-owner-access-tests)
        MODE=linux-service-receiver-tests
        if [ "${8}" = --linux-service-superseded-child-tests ]; then
            LINUX_RECEIVER_PROFILE=superseded-child
        elif [ "${8}" = --linux-service-network-drain-tests ]; then
            LINUX_RECEIVER_PROFILE=network-drain
        elif [ "${8}" = --linux-service-authorization-timeout-tests ]; then
            LINUX_RECEIVER_PROFILE=authorization-timeout
        elif [ "${8}" = --linux-service-committed-requester-exit-tests ]; then
            LINUX_RECEIVER_PROFILE=committed-requester-exit
        elif [ "${8}" = --linux-service-startup-tests ]; then
            LINUX_RECEIVER_PROFILE=startup
        elif [ "${8}" = --linux-service-incumbent-tests ]; then
            LINUX_RECEIVER_PROFILE=incumbent
        elif [ "${8}" = --linux-service-collision-tests ]; then
            LINUX_RECEIVER_PROFILE=collision
        elif [ "${8}" = --linux-service-exclusive-tests ]; then
            LINUX_RECEIVER_PROFILE=exclusive
        elif [ "${8}" = --linux-service-desktop-exclusive-tests ]; then
            LINUX_RECEIVER_PROFILE=desktop-exclusive
        elif [ "${8}" = --linux-service-crash-tests ]; then
            LINUX_RECEIVER_PROFILE=crash
        elif [ "${8}" = --linux-service-child-crash-tests ]; then
            LINUX_RECEIVER_PROFILE=child-crash
        elif [ "${8}" = --linux-service-parent-death-tests ]; then
            LINUX_RECEIVER_PROFILE=parent-death
        elif [ "${8}" = --linux-service-handoff-tests ]; then
            LINUX_RECEIVER_PROFILE=handoff
        elif [ "${8}" = --linux-service-openrc-tests ]; then
            LINUX_RECEIVER_PROFILE=openrc
        elif [ "${8}" = --linux-service-owner-access-tests ]; then
            LINUX_RECEIVER_PROFILE=owner-access
        elif [ "${8}" = --linux-service-stopped-child-tests ]; then
            LINUX_RECEIVER_PROFILE=stopped-child
        fi
        [[ "${9}" =~ ^[0-9a-f]{40}$ ]] && [[ "${10}" =~ ^[0-9a-f]{40}$ ]] \
            && [[ "${11}" =~ ^[0-9a-f]{64}$ ]] && [[ "${12}" =~ ^[0-9a-f]{40}$ ]] || exit 2
        ;;
    10:--linux-flutter-engine-prepare|10:--linux-flutter-engine-build|11:--linux-flutter-engine-prepare)
        MODE=${8#--}
        ENGINE_PREPARE_COMMIT=${9}
        ENGINE_PREPARE_TREE=${10}
        [[ "$ENGINE_PREPARE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
            && [[ "$ENGINE_PREPARE_TREE" =~ ^[0-9a-f]{40}$ ]] || exit 2
        if [ "$#" -eq 11 ]; then
            [ "${11}" = --compositor ] || exit 2
            ENGINE_COMPOSITOR_ONLY=1
        fi
        ;;
    1[3-9]:--rust-tests|[2-9][0-9]:--rust-tests)
        MODE=rust-tests
        RUST_TEST_COMMAND=("${@:13}")
        ;;
    12:--flutter-model-tests)
        MODE=flutter-model-tests
        ;;
    13:--flutter-model-tests)
        [[ "${13}" = --combo-box || "${13}" = --image-quality || "${13}" = --frame-queue || "${13}" = --direct-address || "${13}" = --file-metadata || "${13}" = --password-fields || "${13}" = --share-rdp || "${13}" = --connect-password || "${13}" = --credential-dialog || "${13}" = --terminal-output || "${13}" = --settings-navigation || "${13}" = --recording-directory || "${13}" = --settings-sidebar || "${13}" = --mobile-build-date || "${13}" = --cm-duration || "${13}" = --desktop-theme || "${13}" = --window-dispatch || "${13}" = --keyboard-layout || "${13}" = --menu-button || "${13}" = --help-button || "${13}" = --hold-drag || "${13}" = --locales || "${13}" = --path-labels || "${13}" = --setting-checkbox || "${13}" = --draggable-divider || "${13}" = --list-search || "${13}" = --credential-badge || "${13}" = --peer-search || "${13}" = --tab-selection || "${13}" = --connection-page || "${13}" = --status-refresh || "${13}" = --peer-data || "${13}" = --file-progress || "${13}" = --file-search || "${13}" = --file-columns || "${13}" = --screenshot-save || "${13}" = --clipboard-keystrokes || "${13}" = --floating-position || "${13}" = --virtual-joystick || "${13}" = --virtual-mouse-buttons || "${13}" = --restart-dialog || "${13}" = --custom-scale || "${13}" = --trackpad-speed || "${13}" = --audio-input || "${13}" = --reconnect || "${13}" = --file-navigation || "${13}" = --directory-ordering || "${13}" = --modifier-release || "${13}" = --auto-disconnect ]] || exit 2
        MODE=flutter-model-tests
        FLUTTER_TEST_PROFILE=${13#--}
        ;;
    12:--android-owner-tests)
        MODE=android-owner-tests
        ;;
    12:--android-peer-build)
        MODE=android-peer-build
        ;;
    13:--android-peer-build)
        case "${13}" in
            --linux-service-build) ;;
            --linux-service-artifact-build) SERVICE_ARTIFACT_ONLY=1 ;;
            *) exit 2 ;;
        esac
        MODE=android-peer-build
        PEER_BUILD_PROFILE=bounded
        ;;
    12:--cm-file-replay)
        MODE=cm-file-replay
        ;;
    13:--cm-file-replay)
        [ "${13}" = --directory-download ] || exit 2
        MODE=cm-file-replay
        CM_DIRECTORY_DOWNLOAD=1
        ;;
    12:--android-emulator-boot)
        MODE=android-emulator-boot
        ;;
    13:--android-emulator-boot)
        [ "${13}" = --storage-key-tests ] || exit 2
        MODE=android-emulator-boot
        ANDROID_STORAGE_TESTS=1
        ;;
    12:--android-emulator-app)
        MODE=android-emulator-app
        ;;
    17:--android-emulator-runtime)
        [ "${17}" = recents ] || [ "${17}" = backup-transfer ] || exit 2
        MODE=android-emulator-runtime
        ;;
    20:--android-emulator-runtime|21:--android-emulator-runtime)
        [ "${17}" = peer-lifecycle ] || [ "${17}" = controlled-cm ] || [ "${17}" = storage-reload ] || exit 2
        if [ "$#" -eq 21 ]; then
            { [ "${21}" = --soak ] || [ "${21}" = --network-impairment ] || [ "${21}" = --network-congestion ] || [ "${21}" = --input-latency ] || [ "${21}" = --input-recovery ]; } && [ "${17}" = peer-lifecycle ] || exit 2
        fi
        MODE=android-emulator-runtime
        ;;
    12:--apple-conform)
        MODE=apple-conform
        ;;
    13:--apple-conform)
        [[ "${13}" = --cursor-compile || "${13}" = --file-mode-compile ]] || exit 2
        MODE=apple-conform
        if [ "${13}" = --cursor-compile ]; then
            APPLE_CURSOR_ONLY=1
        else
            APPLE_FILE_MODE_ONLY=1
        fi
        ;;
    18:--linux-flutter-app-replay|19:--linux-flutter-app-replay)
        if [ "$#" -eq 19 ]; then
            case "${19}" in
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
                --session-close) FLUTTER_SESSION_CLOSE=1 ;;
                --monitor-switch) FLUTTER_MONITOR_SWITCH=1 ;;
                --recent-search) FLUTTER_RECENT_SEARCH=1 ;;
                --account-stores) FLUTTER_ACCOUNT_STORES=1 ;;
                --native-components) FLUTTER_NATIVE_COMPONENTS=1 ;;
                --monitor-burst) FLUTTER_MONITOR_SWITCH=2 ;;
                --wake-lock) FLUTTER_SESSION_CLOSE=3 ;;
                --image-quality) FLUTTER_IMAGE_QUALITY=1 ;;
                --quality-restart) FLUTTER_QUALITY_RESTART=1 ;;
                --image-quality-save-failure) FLUTTER_IMAGE_QUALITY_SAVE_FAILURE=1 ;;
                --audio-mute) FLUTTER_AUDIO_MUTE=1 ;;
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
        MODE=flutter-peer-presentation
        FLUTTER_APP_REPLAY=1
        FLUTTER_APP_COMMIT=${13}
        FLUTTER_APP_TREE=${14}
        FLUTTER_APP_RECIPE_SHA256=${15}
        FLUTTER_APP_MANIFEST_SHA256=${16}
        FLUTTER_APP_BUILD_CONTEXT=${17}
        FLUTTER_APP_ENGINE_CONTEXT=${18}
        [[ "$FLUTTER_APP_COMMIT" =~ ^[0-9a-f]{40}$ ]] && [[ "$FLUTTER_APP_TREE" =~ ^[0-9a-f]{40}$ ]] \
            && [[ "$FLUTTER_APP_RECIPE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
            && [[ "$FLUTTER_APP_MANIFEST_SHA256" =~ ^[0-9a-f]{64}$ ]] \
            && [ -n "$FLUTTER_APP_BUILD_CONTEXT" ] && [ "${#FLUTTER_APP_BUILD_CONTEXT}" -le 4096 ] || exit 2
        ;;
    14:--linux-flutter-app-build)
        MODE=flutter-peer-presentation
        FLUTTER_APP_BUILD_ONLY=1
        FLUTTER_APP_BUILD_CONTEXT=${13}
        FLUTTER_APP_ENGINE_CONTEXT=${14}
        [ -n "$FLUTTER_APP_BUILD_CONTEXT" ] && [ "${#FLUTTER_APP_BUILD_CONTEXT}" -le 4096 ] || exit 2
        ;;
    12:--debian-systemd-lifecycle)
        MODE=debian-systemd-lifecycle
        ;;
    13:--dart-audit)
        MODE=dart-audit
        ;;
    13:--rust-audit)
        MODE=rust-audit
        ;;
    *)
        echo 'only scripts/smoke-verifier-vm-authority.sh calls this script' >&2
        exit 2
        ;;
esac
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
readonly RUST_TEST_COMMAND
readonly DOCKER_ARCHIVE=$1
readonly ENTRY_PREFLIGHT=$2
readonly GIT_PACKAGE=/mnt/rustdesk-verifier-inputs/git.deb
readonly EXPECTED_VERSION=$3
readonly EXPECTED_SIZE=$4
readonly EXPECTED_SHA256=$5
readonly EXPECTED_KERNEL_RELEASE=$6
readonly EXPECTED_ROOT_UUID=$7
readonly MODE FLUTTER_APP_BUILD_ONLY FLUTTER_APP_BUILD_CONTEXT
readonly LINUX_RECEIVER_COMMIT=${9:-} LINUX_RECEIVER_TREE=${10:-} \
    LINUX_RECEIVER_MANIFEST_SHA256=${11:-} LINUX_RECEIVER_HARNESS_COMMIT=${12:-}
readonly FLUTTER_TEST_PROFILE
readonly FLUTTER_APP_ENGINE_CONTEXT
if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ] || [ "$FLUTTER_APP_REPLAY" -eq 1 ]; then
    [ -n "$FLUTTER_APP_ENGINE_CONTEXT" ] && [ "${#FLUTTER_APP_ENGINE_CONTEXT}" -le 2048 ] || exit 2
fi
readonly FLUTTER_APP_REPLAY FLUTTER_APP_COMMIT FLUTTER_APP_TREE \
    FLUTTER_APP_RECIPE_SHA256 FLUTTER_APP_MANIFEST_SHA256 FLUTTER_VIEWER_SUSPEND
readonly FLUTTER_NETWORK_IMPAIRMENT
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
readonly RUST_TEST_SOURCE_ARCHIVE=${9:-}
readonly RUST_TEST_SOURCE_ARCHIVE_SHA256=${12:-}
readonly FLUTTER_SOURCE_ARCHIVE=${9:-}
readonly FLUTTER_SOURCE_COMMIT=${10:-}
readonly FLUTTER_SOURCE_TREE=${11:-}
readonly FLUTTER_SOURCE_ARCHIVE_SHA256=${12:-}
readonly ANDROID_OWNER_SOURCE_ARCHIVE=${9:-}
readonly ANDROID_OWNER_SOURCE_COMMIT=${10:-}
readonly ANDROID_OWNER_SOURCE_TREE=${11:-}
readonly ANDROID_OWNER_SOURCE_ARCHIVE_SHA256=${12:-}
readonly ANDROID_EMULATOR_SOURCE_ARCHIVE=${9:-}
readonly ANDROID_EMULATOR_SOURCE_COMMIT=${10:-}
readonly ANDROID_EMULATOR_SOURCE_TREE=${11:-}
readonly ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256=${12:-}
readonly ANDROID_RUNTIME_ARTIFACT_COMMIT=${13:-}
readonly ANDROID_RUNTIME_ARTIFACT_TREE=${14:-}
readonly ANDROID_RUNTIME_APK_SHA256=${15:-}
readonly ANDROID_RUNTIME_TEST_APK_SHA256=${16:-}
readonly ANDROID_RUNTIME_SCENARIO=${17:-}
readonly ANDROID_RUNTIME_PEER_COMMIT=${18:-}
readonly ANDROID_RUNTIME_PEER_TREE=${19:-}
readonly ANDROID_RUNTIME_PEER_MANIFEST_SHA256=${20:-}
readonly ANDROID_RUNTIME_EXTENSION=${21:-}
readonly APPLE_SOURCE_ARCHIVE=${9:-}
readonly APPLE_SOURCE_COMMIT=${10:-}
readonly APPLE_SOURCE_TREE=${11:-}
readonly APPLE_SOURCE_ARCHIVE_SHA256=${12:-}
readonly FLUTTER_PEER_SOURCE_ARCHIVE=${9:-}
readonly FLUTTER_PEER_SOURCE_COMMIT=${10:-}
readonly FLUTTER_PEER_SOURCE_TREE=${11:-}
readonly FLUTTER_PEER_SOURCE_ARCHIVE_SHA256=${12:-}
readonly DART_SOURCE_ARCHIVE=${9:-}
readonly DART_SOURCE_COMMIT=${10:-}
readonly DART_SOURCE_TREE=${11:-}
readonly DART_SOURCE_ARCHIVE_SHA256=${12:-}
readonly DART_AUDIT_IMAGE_ARCHIVE=${13:-}
readonly RUST_AUDIT_SOURCE_ARCHIVE=${9:-}
readonly RUST_AUDIT_SOURCE_COMMIT=${10:-}
readonly RUST_AUDIT_SOURCE_TREE=${11:-}
readonly RUST_AUDIT_SOURCE_ARCHIVE_SHA256=${12:-}
readonly RUST_AUDIT_IMAGE_ARCHIVE=${13:-}
readonly DEV_CHECK_ARCHIVE=${9:-}
readonly LIFECYCLE_ARTIFACT=${10:-}
readonly LIFECYCLE_ARTIFACT_SHA256=${11:-}
readonly LIFECYCLE_COMMIT=${12:-}
readonly AUTHORITY_ROOT=/run/rustdesk-verifier-vm
readonly MARKER=$AUTHORITY_ROOT/authority
readonly CONFIG_ROOT=$AUTHORITY_ROOT/docker-config
readonly CONFIG=$CONFIG_ROOT/config.json
readonly ROOT=/var/tmp/rustdesk-verifier-authority
readonly BIN=$ROOT/bin
readonly CLIENT=/usr/bin/docker
readonly DAEMON_PATH=$BIN:/usr/sbin:/usr/bin:/sbin:/bin
readonly DATA=$ROOT/data
readonly EXEC=$ROOT/exec
readonly SOCK=$AUTHORITY_ROOT/docker.sock
readonly PIDFILE=$AUTHORITY_ROOT/docker.pid
readonly DAEMON_IDENTITY=$AUTHORITY_ROOT/docker.identity
readonly LOG=$ROOT/dockerd.log
readonly VERIFY_REPO=/mnt/rustdesk-verifier-inputs/repo
readonly SYSTEMD_RUNTIME_LIBS_SCRIPT=$VERIFY_REPO/scripts/stage-debian-systemd-runtime-libs.sh
readonly SYSTEMD_LIFECYCLE_SCRIPT=$VERIFY_REPO/scripts/smoke-debian-systemd-lifecycle-guest.sh
readonly OFFLINE_IMAGE_PROVENANCE=$VERIFY_REPO/scripts/offline-image-provenance.py
readonly GIT_RUNTIME_ROOT=/opt/rustdesk-verifier-git
readonly VERIFIER_VM_NOFILE_LIMIT=524544

DAEMON_PID=
CONTAINER_ID=
LIFECYCLE_LIBS_MOUNTED=0
SEALED_INPUTS_MOUNTED=0
RUST_AUDIT_VENDOR_MOUNTED=0
APPLE_VENDOR_MOUNTED=0
ANDROID_RUST_ONLINE_MOUNTED=0
ANDROID_EMULATOR_ONLINE_MOUNTED=0
ANDROID_EMULATOR_RUNTIME_ONLINE_MOUNTED=0
ANDROID_ARTIFACT_OUTPUT_MOUNTED=0
ANDROID_ARTIFACT_INPUT_MOUNTED=0
ANDROID_PEER_ARTIFACT_INPUT_MOUNTED=0
ANDROID_RUNTIME_FAILURE_MOUNTED=0
FLUTTER_PEER_SOURCE_MOUNTED=0
FLUTTER_PEER_ONLINE_MOUNTED=0
FLUTTER_PEER_FAILURE_MOUNTED=0
FLUTTER_APP_OUTPUT_MOUNTED=0
FLUTTER_APP_INPUT_MOUNTED=0
ENGINE_INPUT_MOUNTS=()
ENGINE_OUTPUT_MOUNTED=0

fail() {
    printf 'verifier-VM guest: %s\n' "$*" >&2
    exit 1
}

process_start_time() {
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
    printf '%s\n' "${fields[19]}"
}

provision_git_runtime() {
    local mount_options
    case "$SIZE_VERIFIER_VM_GIT_PACKAGE" in
        0|*[!0-9]*|'') fail 'Git package size pin is malformed' ;;
    esac
    [[ "$SHA256_VERIFIER_VM_GIT_PACKAGE" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Git package digest pin is malformed'
    case "$SIZE_VERIFIER_VM_GIT_BINARY" in
        0|*[!0-9]*|'') fail 'Git binary size pin is malformed' ;;
    esac
    [[ "$SHA256_VERIFIER_VM_GIT_BINARY" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Git binary digest pin is malformed'
    [ -f "$GIT_PACKAGE" ] && [ ! -L "$GIT_PACKAGE" ] \
        && [ "$(/usr/bin/stat -c '%a:%h:%s' -- "$GIT_PACKAGE")" = \
             "400:1:$SIZE_VERIFIER_VM_GIT_PACKAGE" ] \
        || fail 'Git package payload metadata differs'
    mount_options="$(/usr/bin/findmnt -n -o OPTIONS --target "$GIT_PACKAGE")" \
        || fail 'Git package payload mount is absent'
    case ",$mount_options," in *,ro,*) ;; *) fail 'Git package payload is not read-only' ;; esac
    case ",$mount_options," in *,nodev,*) ;; *) fail 'Git package payload permits devices' ;; esac
    case ",$mount_options," in *,nosuid,*) ;; *) fail 'Git package payload permits set-user-ID execution' ;; esac
    case ",$mount_options," in *,noexec,*) ;; *) fail 'Git package payload permits direct execution' ;; esac
    [ "$(/usr/bin/sha256sum "$GIT_PACKAGE" | /usr/bin/awk '{print $1}')" = \
      "$SHA256_VERIFIER_VM_GIT_PACKAGE" ] \
        || fail 'Git package payload digest differs'
    [ "$(/usr/bin/dpkg-deb --field "$GIT_PACKAGE" Package)" = git ] \
        && [ "$(/usr/bin/dpkg-deb --field "$GIT_PACKAGE" Version)" = \
             "$VERIFIER_VM_GIT_PACKAGE_VERSION" ] \
        && [ "$(/usr/bin/dpkg-deb --field "$GIT_PACKAGE" Architecture)" = amd64 ] \
        || fail 'Git package payload identity differs'

    for destination in /usr/bin/git /usr/lib/git-core /usr/share/git-core; do
        [ ! -e "$destination" ] && [ ! -L "$destination" ] \
            || fail "Git runtime destination is already occupied: $destination"
    done
    [ ! -e "$GIT_RUNTIME_ROOT" ] && [ ! -L "$GIT_RUNTIME_ROOT" ] \
        || fail 'private Git runtime root is already occupied'
    /usr/bin/install -d -m 0700 -- "$GIT_RUNTIME_ROOT"
    /usr/bin/dpkg-deb --extract "$GIT_PACKAGE" "$GIT_RUNTIME_ROOT" \
        || fail 'cannot extract the authenticated Git runtime'
    /usr/bin/chmod -R a-w -- "$GIT_RUNTIME_ROOT"
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$GIT_RUNTIME_ROOT")" = 0:0:555 ] \
        || fail 'private Git runtime root metadata differs'
    [ -z "$(/usr/bin/find "$GIT_RUNTIME_ROOT" -xdev \
        \( \( ! -type d -a ! -type f -a ! -type l \) \
           -o \( ! -type l -a \( -perm /022 -o -perm /6000 \) \) \) \
        -print -quit)" ] \
        || fail 'private Git runtime contains a special or writable entry'
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$GIT_RUNTIME_ROOT/usr/bin/git")" = \
      "0:0:555:1:$SIZE_VERIFIER_VM_GIT_BINARY" ] \
        && [ "$(/usr/bin/sha256sum "$GIT_RUNTIME_ROOT/usr/bin/git" | /usr/bin/awk '{print $1}')" = \
             "$SHA256_VERIFIER_VM_GIT_BINARY" ] \
        && [ -d "$GIT_RUNTIME_ROOT/usr/lib/git-core" ] \
        && [ ! -L "$GIT_RUNTIME_ROOT/usr/lib/git-core" ] \
        && [ -d "$GIT_RUNTIME_ROOT/usr/share/git-core/templates" ] \
        && [ ! -L "$GIT_RUNTIME_ROOT/usr/share/git-core/templates" ] \
        || fail 'private Git runtime layout or binary identity differs'

    /usr/bin/install -m 0555 -- "$GIT_RUNTIME_ROOT/usr/bin/git" /usr/bin/git
    /bin/cp -a -- "$GIT_RUNTIME_ROOT/usr/lib/git-core" /usr/lib/git-core
    /bin/cp -a -- "$GIT_RUNTIME_ROOT/usr/share/git-core" /usr/share/git-core
    /usr/bin/chmod -R a-w -- /usr/lib/git-core /usr/share/git-core
    [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- /usr/bin/git)" = \
      "0:0:555:1:$SIZE_VERIFIER_VM_GIT_BINARY" ] \
        && [ "$(/usr/bin/sha256sum /usr/bin/git | /usr/bin/awk '{print $1}')" = \
             "$SHA256_VERIFIER_VM_GIT_BINARY" ] \
        || fail 'provisioned Git binary identity differs'
    [ "$(/usr/bin/env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
        /usr/bin/git --version)" = 'git version 2.39.5' ] \
        || fail 'provisioned Git runtime version differs'
    printf 'VERIFIER_VM_GIT_RUNTIME=pass source=pinned-deb version=2.39.5 root=vm-ephemeral network=none\n'
}

prepare_engine_xvfb() {
    local work=$ROOT/engine-xvfb inspect status=0
    local xvfb_inputs=${1:-/mnt/rustdesk-verifier-inputs/xvfb-debs}
    local xvfb_scripts=${2:-$VERIFY_REPO/scripts}
    install -d -o 1000 -g 1000 -m 0700 "$work" "$work/debs" "$work/root"
    CONTAINER_ID="$(
        "$CLIENT" --host "unix://$SOCK" create --name rustdesk-engine-xvfb-prepare \
            --pull=never --network=none --read-only --user 1000:1000 \
            --cap-drop=ALL --security-opt=no-new-privileges --security-opt=apparmor=docker-default \
            --memory=512m --memory-swap=512m --cpus=2 --pids-limit=128 \
            --ulimit nofile=1024:1024 --ulimit core=0:0 --ulimit fsize=536870912:536870912 \
            --tmpfs /tmp:rw,noexec,nosuid,nodev,size=16m,mode=700,uid=1000,gid=1000 \
            --mount "type=bind,source=$xvfb_scripts/smoke-xvfb-prepare.sh,target=/work/scripts/smoke-xvfb-prepare.sh,readonly" \
            --mount "type=bind,source=$xvfb_scripts/smoke-xvfb-packages.tsv,target=/work/scripts/smoke-xvfb-packages.tsv,readonly" \
            --mount "type=bind,source=$xvfb_scripts/smoke-xvfb-files.tsv,target=/work/scripts/smoke-xvfb-files.tsv,readonly" \
            --mount "type=bind,source=$xvfb_inputs,target=/xvfb-inputs,readonly,bind-recursive=disabled" \
            --mount "type=bind,source=$work/debs,target=/xvfb-debs,bind-recursive=disabled" \
            --mount "type=bind,source=$work/root,target=/xvfb-root,bind-recursive=disabled" \
            --workdir /tmp "$DEV_CHECK_IMAGE_CONFIG_ID" /bin/bash /work/scripts/smoke-xvfb-prepare.sh
    )" || fail 'cannot create the confined engine Xvfb preparation container'
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'engine Xvfb preparation container ID differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.Image}}|{{.Config.User}}|{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}|{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.UTSMode}}|{{.HostConfig.CgroupnsMode}}|{{json .HostConfig.Devices}}|{{json .HostConfig.PortBindings}}' "$CONTAINER_ID")"
    [ "$inspect" = "$DEV_CHECK_IMAGE_CONFIG_ID|1000:1000|none|true|536870912|536870912|2000000000|128|[\"ALL\"]|[\"no-new-privileges\",\"apparmor=docker-default\"]|false||private||private|[]|{}" ] \
        || fail 'engine Xvfb preparation container envelope differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{range $i, $m := .Mounts}}{{if $i}}{{println}}{{end}}{{$m.Type}}|{{$m.Source}}|{{$m.Destination}}|{{$m.RW}}{{end}}' "$CONTAINER_ID" | LC_ALL=C sort)"
    [ "$inspect" = "$(printf '%s\n' \
        "bind|$xvfb_scripts/smoke-xvfb-prepare.sh|/work/scripts/smoke-xvfb-prepare.sh|false" \
        "bind|$xvfb_scripts/smoke-xvfb-packages.tsv|/work/scripts/smoke-xvfb-packages.tsv|false" \
        "bind|$xvfb_scripts/smoke-xvfb-files.tsv|/work/scripts/smoke-xvfb-files.tsv|false" \
        "bind|$xvfb_inputs|/xvfb-inputs|false" \
        "bind|$work/debs|/xvfb-debs|true" "bind|$work/root|/xvfb-root|true" | LC_ALL=C sort)" ] \
        || fail 'engine Xvfb preparation mount envelope differs'
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" || status=$?
    [ "$status" -eq 0 ] \
        && [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || fail "engine Xvfb preparation exited $status"
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
}

run_linux_flutter_engine_prepare() {
    local role mountpoint options load_output inspect principal refusal
    local helper=$VERIFY_REPO/scripts/prepare-flutter-linux-engine.py
    local patch=$VERIFY_REPO/res/flutter/linux-accessibility-retirement.patch
    local test=$VERIFY_REPO/scripts/test-flutter-linux-accessible-retirement.cc
    local settings_test=$VERIFY_REPO/scripts/test-flutter-linux-settings.cc
    local compositor_test=$VERIFY_REPO/scripts/test-flutter-linux-compositor.cc
    local passwd=$ROOT/engine.passwd passwd_before
    local archive=/mnt/rustdesk-verifier-inputs/devcheck.docker.tar.gz
    local work=$ROOT/engine-prepare-work helper_before status=0
    local memory=2g memory_bytes=2147483648 cpus=2 nano_cpus=2000000000
    local -a helper_args=() output_mounts=()
    if [ "$ENGINE_COMPOSITOR_ONLY" -eq 1 ]; then
        helper_args=(--compositor)
    fi
    if [ "$MODE" = linux-flutter-engine-build ]; then
        memory=12g; memory_bytes=12884901888; cpus=4; nano_cpus=4000000000
        helper_args=(--build "$ENGINE_PREPARE_COMMIT" "$ENGINE_PREPARE_TREE")
        mkdir /mnt/rustdesk-flutter-engine-output
        mount -t virtiofs -o rw,nodev,nosuid,noexec rustdesk-flutter-engine-output /mnt/rustdesk-flutter-engine-output \
            || fail 'cannot mount inert engine artifact output'
        ENGINE_OUTPUT_MOUNTED=1
        options="$(findmnt -n -o OPTIONS --target /mnt/rustdesk-flutter-engine-output)"
        for option in rw nodev nosuid noexec; do
            case ",$options," in *,$option,*) ;; *) fail "engine output lacks $option" ;; esac
        done
        [ "$(stat -c '%u:%g:%a' -- /mnt/rustdesk-flutter-engine-output)" = 1000:1000:700 ] \
            && [ -z "$(find /mnt/rustdesk-flutter-engine-output -mindepth 1 -print -quit)" ] \
            || fail 'engine output authority differs'
        output_mounts=(
            --mount "type=bind,source=/mnt/rustdesk-flutter-engine-output,target=/output,bind-recursive=disabled"
            --mount "type=bind,source=$VERIFY_REPO/scripts/publish-artifact-result.py,target=/authority/publish.py,readonly"
        )
    fi
    helper_before="$(sha256sum "$helper" "$patch" "$test" "$settings_test" "$compositor_test" "$VERIFY_REPO/scripts/smoke-xvfb-prepare.sh" \
        "$VERIFY_REPO/scripts/smoke-xvfb-packages.tsv" "$VERIFY_REPO/scripts/smoke-xvfb-files.tsv")"
    [ -f "$helper" ] && [ ! -L "$helper" ] || fail 'engine preparation source is absent'
    for principal in 0:0 4001:4001; do
        status=0
        setpriv --reuid="${principal%:*}" --regid="${principal#*:}" --clear-groups \
            /usr/bin/python3 -I -S "$helper" >"$ROOT/engine-principal-refusal" 2>&1 || status=$?
        refusal="$(<"$ROOT/engine-principal-refusal")"
        [ "$status" -eq 1 ] \
            && [ "$refusal" = 'engine preparation: engine preparation requires UID/GID 1000' ] \
            && [ ! -e "$work" ] \
            || fail "engine preparation principal refusal differs: $principal status=$status $refusal"
    done
    printf 'ENGINE_PREPARE_PRINCIPALS=pass root=refused foreign=refused work=absent\n'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$archive")" = "1000:1000:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        && [ "$(sha256sum "$archive" | awk '{print $1}')" = "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'engine preparation image archive differs'
    setpriv --reuid=1000 --regid=1000 --clear-groups /bin/bash "$ENTRY_PREFLIGHT"
    load_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
                --archive "$archive" --archive-sha "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
                --archive-size "$SIZE_DEV_CHECK_IMAGE_ARCHIVE" --role devcheck \
                --expected-id "$DEV_CHECK_IMAGE_ID" --base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}" \
                --dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE" --dpkg-sha "$SHA256_DEV_CHECK_DPKG_MANIFEST" \
                --cargo-sha "$SHA256_DEV_CHECK_CARGO" --rustc-sha "$SHA256_DEV_CHECK_RUSTC" \
                --debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT" --security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT" \
                --source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH" \
                --config-id "$DEV_CHECK_IMAGE_CONFIG_ID" --manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID"
    )" || fail 'engine preparation image verification/load failed'
    [ "$load_output" = "loaded and verified devcheck $DEV_CHECK_IMAGE_ID" ] \
        || fail 'engine preparation image load receipt differs'
    prepare_engine_xvfb
    mkdir "$work"
    chown 1000:1000 "$work"
    printf '%s\n' 'root:x:0:0:root:/root:/usr/sbin/nologin' \
        'engine-evidence:x:1000:1000:Engine evidence:/work/home:/usr/sbin/nologin' > "$passwd"
    chown 1000:1000 "$passwd"
    chmod 0400 "$passwd"
    passwd_before="$(sha256sum "$passwd")"
    local -a mounts=(
        "${output_mounts[@]}"
        --mount "type=bind,source=$helper,target=/authority/prepare.py,readonly"
        --mount "type=bind,source=$patch,target=/authority/retirement.patch,readonly"
        --mount "type=bind,source=$test,target=/authority/node-test.cc,readonly"
        --mount "type=bind,source=$settings_test,target=/authority/settings-test.cc,readonly"
        --mount "type=bind,source=$compositor_test,target=/authority/compositor-test.cc,readonly"
        --mount "type=bind,source=$passwd,target=/etc/passwd,readonly,bind-recursive=disabled"
        --mount "type=bind,source=$VERIFY_REPO/scripts/pins.env,target=/authority/pins.env,readonly"
        --mount "type=bind,source=$VERIFY_REPO/scripts/smoke-xvfb-files.tsv,target=/authority/xvfb-files.tsv,readonly"
        --mount "type=bind,source=$ROOT/engine-xvfb/root,target=/xvfb-root,readonly,bind-recursive=disabled"
        --mount "type=bind,source=$ROOT/engine-xvfb/root/usr/bin/xkbcomp,target=/usr/bin/xkbcomp,readonly"
        --mount "type=bind,source=$work,target=/work"
    )
    for role in graph git-metadata sysroots; do
        mountpoint="/mnt/rustdesk-engine-$role"
        mkdir "$mountpoint"
        mount -t virtiofs -o ro,nodev,nosuid,noexec "rustdesk-engine-$role" "$mountpoint" \
            || fail "cannot mount the engine $role input"
        ENGINE_INPUT_MOUNTS+=("$mountpoint")
        options="$(findmnt -n -o OPTIONS --target "$mountpoint")"
        for option in ro nodev nosuid noexec; do
            case ",$options," in *,$option,*) ;; *) fail "engine $role input lacks $option" ;; esac
        done
        [ "$(stat -c '%u:%g:%a' -- "$mountpoint")" = 1000:1000:700 ] \
            || fail "engine $role input principal differs"
        mounts+=(--mount "type=bind,source=$mountpoint,target=/inputs/$role,readonly")
    done
    CONTAINER_ID="$(
        "$CLIENT" --host "unix://$SOCK" create --name rustdesk-engine-prepare \
            --pull=never --network=none --read-only --user 1000:1000 \
            --cap-drop=ALL --security-opt=no-new-privileges --security-opt=apparmor=docker-default \
            --memory="$memory" --memory-swap="$memory" --cpus="$cpus" --pids-limit=128 \
            --ulimit nofile=1024:1024 --ulimit core=0:0 --ulimit fsize=536870912:536870912 \
            --tmpfs /tmp:rw,noexec,nosuid,nodev,size=16m,mode=700,uid=1000,gid=1000 \
            --workdir /work "${mounts[@]}" \
            "$DEV_CHECK_IMAGE_CONFIG_ID" /usr/bin/python3 -I -S /authority/prepare.py "${helper_args[@]}"
    )" || fail 'cannot create the confined engine preparation container'
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'engine preparation container ID differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.Image}}|{{.Config.User}}|{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}' "$CONTAINER_ID")"
    [ "$inspect" = "$DEV_CHECK_IMAGE_CONFIG_ID|1000:1000|none|true|$memory_bytes|$memory_bytes|$nano_cpus|128|[\"ALL\"]|[\"no-new-privileges\",\"apparmor=docker-default\"]" ] \
        || fail "engine preparation container envelope differs: $inspect"
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.UTSMode}}|{{.HostConfig.CgroupnsMode}}|{{json .HostConfig.Devices}}|{{json .HostConfig.PortBindings}}' "$CONTAINER_ID")"
    [ "$inspect" = 'false||private||private|[]|{}' ] \
        || fail 'engine preparation namespace/device/port envelope differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{range $i, $m := .Mounts}}{{if $i}}{{println}}{{end}}{{$m.Type}}|{{$m.Source}}|{{$m.Destination}}|{{$m.RW}}{{end}}' "$CONTAINER_ID" \
        | LC_ALL=C sort)"
    local expected_mounts
    expected_mounts="$(printf '%s\n' \
        "bind|$helper|/authority/prepare.py|false" \
        "bind|$patch|/authority/retirement.patch|false" \
        "bind|$test|/authority/node-test.cc|false" \
        "bind|$settings_test|/authority/settings-test.cc|false" \
        "bind|$compositor_test|/authority/compositor-test.cc|false" \
        "bind|$passwd|/etc/passwd|false" \
        "bind|$VERIFY_REPO/scripts/pins.env|/authority/pins.env|false" \
        "bind|$VERIFY_REPO/scripts/smoke-xvfb-files.tsv|/authority/xvfb-files.tsv|false" \
        "bind|$ROOT/engine-xvfb/root|/xvfb-root|false" \
        "bind|$ROOT/engine-xvfb/root/usr/bin/xkbcomp|/usr/bin/xkbcomp|false" \
        "bind|$work|/work|true" \
        'bind|/mnt/rustdesk-engine-graph|/inputs/graph|false' \
        'bind|/mnt/rustdesk-engine-git-metadata|/inputs/git-metadata|false' \
        'bind|/mnt/rustdesk-engine-sysroots|/inputs/sysroots|false')"
    if [ "$MODE" = linux-flutter-engine-build ]; then
        expected_mounts+=$'\n'"bind|/mnt/rustdesk-flutter-engine-output|/output|true"
        expected_mounts+=$'\n'"bind|$VERIFY_REPO/scripts/publish-artifact-result.py|/authority/publish.py|false"
    fi
    [ "$inspect" = "$(printf '%s\n' "$expected_mounts" | LC_ALL=C sort)" ] \
        || fail "engine preparation mount envelope differs: $inspect"
    status=0
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" || status=$?
    [ "$status" -eq 0 ] || fail "engine preparation exited $status"
    [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || fail 'engine preparation container is not successfully terminal'
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    "$CLIENT" --host "unix://$SOCK" image rm "$DEV_CHECK_IMAGE_CONFIG_ID" >/dev/null
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        && [ -z "$("$CLIENT" --host "unix://$SOCK" image ls -aq)" ] \
        || fail 'engine preparation left container/image state'
    [ "$(sha256sum "$helper" "$patch" "$test" "$settings_test" "$compositor_test" "$VERIFY_REPO/scripts/smoke-xvfb-prepare.sh" \
        "$VERIFY_REPO/scripts/smoke-xvfb-packages.tsv" "$VERIFY_REPO/scripts/smoke-xvfb-files.tsv")" = "$helper_before" ] \
        || fail 'engine preparation source changed'
    [ "$(sha256sum "$passwd")" = "$passwd_before" ] || fail 'engine passwd fixture changed'
    setpriv --reuid=1000 --regid=1000 --clear-groups /bin/bash "$ENTRY_PREFLIGHT"
    stop_docker_authority
    for mountpoint in "${ENGINE_INPUT_MOUNTS[@]}"; do
        umount "$mountpoint" || fail 'cannot retire an engine input mount'
    done
    ENGINE_INPUT_MOUNTS=()
    if [ "$ENGINE_OUTPUT_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-flutter-engine-output || fail 'cannot retire engine artifact output'
        ENGINE_OUTPUT_MOUNTED=0
    fi
    printf 'FLUTTER_ENGINE_PREPARE_VM=pass commit=%s tree=%s helper_sha256=%s runtime=%s uid=1000 gid=1000 inputs=readonly-landlocked vm_network=none container_network=none cleanup=joined\n' \
        "$ENGINE_PREPARE_COMMIT" "$ENGINE_PREPARE_TREE" "$(sha256sum "$helper" | awk '{print $1}')" \
        "$DEV_CHECK_IMAGE_CONFIG_ID"
}

run_linux_service_receiver_tests() {
    local work=/var/tmp/rustdesk-linux-service-receiver inspect load_output status=0
    local -a native_args=()
    local prepare_arg=--prepare-container
    if [ "$LINUX_RECEIVER_PROFILE" = openrc ]; then
        prepare_arg=--prepare-openrc-container
    fi
    local helper=$VERIFY_REPO/scripts/test-linux-service-receiver-native.py
    local native=$VERIFY_REPO/libs/libxdo-sys-stub/native
    local archive=/mnt/rustdesk-verifier-inputs/devcheck.docker.tar.gz
    local runtime=/usr/local/lib/rustdesk-receiver-fixture source_before
    source_before="$(sha256sum "$helper" "$VERIFY_REPO/scripts/test-linux-logind-session-selection.py" \
        "$VERIFY_REPO/scripts/verify-linux-service-password-ipc.py" \
        "$VERIFY_REPO/res/rustdesk.service" "$VERIFY_REPO/res/com.carriez.RustDesk.policy" \
        "$VERIFY_REPO/res/service-managers/openrc/rustdesk" \
        "$native/build.py" "$native/xdo.c" "$native/xdo.h" "$native/xdo_version.h" "$native/COPYRIGHT" "$native/SOURCE.txt")"
    load_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
                --archive "$archive" --archive-sha "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
                --archive-size "$SIZE_DEV_CHECK_IMAGE_ARCHIVE" --role devcheck \
                --expected-id "$DEV_CHECK_IMAGE_ID" --base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}" \
                --dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE" --dpkg-sha "$SHA256_DEV_CHECK_DPKG_MANIFEST" \
                --cargo-sha "$SHA256_DEV_CHECK_CARGO" --rustc-sha "$SHA256_DEV_CHECK_RUSTC" \
                --debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT" --security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT" \
                --source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH" \
                --config-id "$DEV_CHECK_IMAGE_CONFIG_ID" --manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID"
    )" || fail 'Linux receiver verifier image verification/load failed'
    [ "$load_output" = "loaded and verified devcheck $DEV_CHECK_IMAGE_ID" ] \
        || fail 'Linux receiver image load receipt differs'
    prepare_engine_xvfb
    install -d -m 0711 "$work"
    install -d -o 1000 -g 1000 -m 0700 "$work/prepared"
    install -d -o 1000 -g 1000 -m 0700 "$work/libraries"
    CONTAINER_ID="$("$CLIENT" --host "unix://$SOCK" create \
        --name rustdesk-linux-receiver-prepare --pull=never --network=none --read-only --user 1000:1000 \
        --cap-drop=ALL --security-opt=no-new-privileges --security-opt=apparmor=docker-default \
        --cgroupns=private --ipc=private --memory=512m --memory-swap=512m --cpus=2 --pids-limit=64 \
        --ulimit nofile=1024:1024 --ulimit core=0:0 --ulimit fsize=67108864:67108864 \
        --tmpfs /tmp:rw,noexec,nosuid,nodev,size=16m,mode=700,uid=1000,gid=1000 \
        --mount "type=bind,source=$native,target=/native,readonly" \
        --mount "type=bind,source=$helper,target=/fixture.py,readonly" \
        --mount "type=bind,source=$ROOT/engine-xvfb/root,target=/xvfb-root,readonly" \
        --mount "type=bind,source=$work/prepared,target=/out,bind-recursive=disabled" \
        --workdir /tmp "$DEV_CHECK_IMAGE_CONFIG_ID" /usr/bin/python3 -B -I -S /fixture.py "$prepare_arg")" \
        || fail 'cannot create the confined native receiver preparer'
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'native receiver preparer ID differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.Image}}|{{.Config.User}}|{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}|{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.UTSMode}}|{{.HostConfig.CgroupnsMode}}|{{json .HostConfig.Devices}}|{{json .HostConfig.PortBindings}}' "$CONTAINER_ID")"
    [ "$inspect" = "$DEV_CHECK_IMAGE_CONFIG_ID|1000:1000|none|true|536870912|536870912|2000000000|64|[\"ALL\"]|[\"no-new-privileges\",\"apparmor=docker-default\"]|false||private||private|[]|{}" ] \
        || fail 'native receiver preparer envelope differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{range $i, $m := .Mounts}}{{if $i}}{{println}}{{end}}{{$m.Type}}|{{$m.Source}}|{{$m.Destination}}|{{$m.RW}}{{end}}' "$CONTAINER_ID" | LC_ALL=C sort)"
    [ "$inspect" = "$(printf '%s\n' "bind|$native|/native|false" \
        "bind|$helper|/fixture.py|false" "bind|$ROOT/engine-xvfb/root|/xvfb-root|false" \
        "bind|$work/prepared|/out|true" | LC_ALL=C sort)" ] \
        || fail 'native receiver preparer mount envelope differs'
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" || status=$?
    [ "$status" -eq 0 ] \
        && [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || fail 'native receiver preparer failed'
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    install -d -m 0755 /usr/share/rustdesk /usr/lib/rustdesk-fork "$runtime"
    install -m 0755 /mnt/rustdesk-verifier-inputs/receiver/rustdesk /usr/share/rustdesk/rustdesk
    install -m 0755 /mnt/rustdesk-verifier-inputs/receiver/probe_client "$work/probe_client"
    ln -s ../share/rustdesk/rustdesk /usr/bin/rustdesk
    install -m 0644 "$work/prepared/libxdo.so.3" /usr/lib/rustdesk-fork/libxdo.so.3
    setpriv --reuid=1000 --regid=1000 --clear-groups \
        --bounding-set=-all --inh-caps=-all --ambient-caps=-all --no-new-privs \
        /bin/bash "$SYSTEMD_RUNTIME_LIBS_SCRIPT" /usr/share/rustdesk/rustdesk \
            /usr/lib/rustdesk-fork/libxdo.so.3 "$work/libraries" \
        || fail 'production receiver runtime library staging failed'
    stop_docker_authority
    /usr/bin/python3 -B -I -S "$helper" --install-polkit \
        "$POLKIT_RUNTIME_CANDIDATE_ARCHIVE_SHA256" "$POLKIT_RUNTIME_CANDIDATE_MANIFEST_SHA256" \
        || fail 'signed native authorization runtime installation failed'
    # The signed package closure owns libc and its matching ELF interpreter.
    # Only product dependencies absent from the base need this extra directory.
    local library
    for library in "$work/libraries/"* "$work/prepared/x11-libraries/"*; do
        case "${library##*/}" in
            ld-linux*|libc.so.*|libm.so.*|libpthread.so.*|libdl.so.*|librt.so.*|libutil.so.*|libanl.so.*|libresolv.so.*) continue ;;
        esac
        if [ -e "$runtime/${library##*/}" ]; then
            cmp -s "$library" "$runtime/${library##*/}" || fail 'receiver library basename collision'
        else
            install -m 0644 "$library" "$runtime/"
        fi
    done
    find "$ROOT/engine-xvfb/root/usr/lib" -type f -name '*.so*' \
        -exec install -m 0644 {} "$runtime/" \;
    install -m 0755 "$ROOT/engine-xvfb/root/usr/bin/Xvfb" "$work/Xvfb"
    install -m 0755 "$ROOT/engine-xvfb/root/usr/bin/xkbcomp" /usr/bin/xkbcomp
    cp -a "$work/prepared/xkb" "$work/xkb"
    chown -R root:root "$work/xkb"
    printf '%s\n' "$runtime" > /etc/ld.so.conf.d/rustdesk-receiver-fixture.conf
    /usr/sbin/ldconfig
    if [ "$LINUX_RECEIVER_PROFILE" = superseded-child ]; then
        native_args+=(--superseded-child)
    elif [ "$LINUX_RECEIVER_PROFILE" = network-drain ]; then
        native_args+=(--network-drain)
    elif [ "$LINUX_RECEIVER_PROFILE" = authorization-timeout ]; then
        native_args+=(--authorization-timeout)
    elif [ "$LINUX_RECEIVER_PROFILE" = committed-requester-exit ]; then
        native_args+=(--committed-requester-exit)
    elif [ "$LINUX_RECEIVER_PROFILE" = startup ]; then
        native_args+=(--startup)
    elif [ "$LINUX_RECEIVER_PROFILE" = incumbent ]; then
        native_args+=(--incumbent)
    elif [ "$LINUX_RECEIVER_PROFILE" = collision ]; then
        native_args+=(--collisions)
    elif [ "$LINUX_RECEIVER_PROFILE" = exclusive ]; then
        native_args+=(--exclusive)
    elif [ "$LINUX_RECEIVER_PROFILE" = desktop-exclusive ]; then
        native_args+=(--desktop-exclusive)
    elif [ "$LINUX_RECEIVER_PROFILE" = crash ]; then
        native_args+=(--crash)
    elif [ "$LINUX_RECEIVER_PROFILE" = child-crash ]; then
        native_args+=(--child-crash)
    elif [ "$LINUX_RECEIVER_PROFILE" = parent-death ]; then
        native_args+=(--parent-death)
    elif [ "$LINUX_RECEIVER_PROFILE" = handoff ]; then
        native_args+=(--handoff)
    elif [ "$LINUX_RECEIVER_PROFILE" = openrc ]; then
        native_args+=(--openrc)
    elif [ "$LINUX_RECEIVER_PROFILE" = owner-access ]; then
        native_args+=(--owner-access)
    elif [ "$LINUX_RECEIVER_PROFILE" = stopped-child ]; then
        native_args+=(--stopped-child)
    fi
    /usr/bin/python3 -B -I -S "$helper" "$LINUX_RECEIVER_COMMIT" "$LINUX_RECEIVER_TREE" \
        "$LINUX_RECEIVER_MANIFEST_SHA256" "$POLKIT_RUNTIME_CANDIDATE_ARCHIVE_SHA256" \
        "$POLKIT_RUNTIME_CANDIDATE_MANIFEST_SHA256" "${native_args[@]}" || fail 'installed Linux receiver native scenario failed'
    [ "$(sha256sum "$helper" "$VERIFY_REPO/scripts/test-linux-logind-session-selection.py" \
        "$VERIFY_REPO/scripts/verify-linux-service-password-ipc.py" \
        "$VERIFY_REPO/res/rustdesk.service" "$VERIFY_REPO/res/com.carriez.RustDesk.policy" \
        "$VERIFY_REPO/res/service-managers/openrc/rustdesk" \
        "$native/build.py" "$native/xdo.c" "$native/xdo.h" "$native/xdo_version.h" "$native/COPYRIGHT" "$native/SOURCE.txt")" = "$source_before" ] \
        || fail 'native Linux receiver fixture source changed'
    printf 'LINUX_SERVICE_RECEIVER_VM=pass harness=%s manifest=%s source=readonly network=none docker=retired cleanup=joined\n' \
        "$LINUX_RECEIVER_HARNESS_COMMIT" "$LINUX_RECEIVER_MANIFEST_SHA256"
}

# What protects the host: its sockets, and the queue that admits a VM only while memory and disk are free.
run_harness_tests() {
    local test
    stop_docker_authority
    for test in "test-vm-host-network.py" "test-vm-storage-watch.py $VERIFY_REPO/scripts/vm-transient-storage.py"; do
        # shellcheck disable=SC2086 -- the second one takes an argument.
        setpriv --reuid=4000 --regid=4000 --clear-groups --bounding-set=-all --inh-caps=-all --ambient-caps=-all \
            --no-new-privs env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            timeout --signal=TERM --kill-after=2s 180s prlimit --as=536870912 --nofile="64:$VERIFIER_VM_NOFILE_LIMIT" --core=0 \
            python3 -B -I -S "$VERIFY_REPO"/scripts/$test 2>&1 || fail "$test failed"
    done
}

run_debian_maintainer_tests() {
    local fixture=$VERIFY_REPO/scripts/test-debian-maintainer-native.py
    local output=$ROOT/debian-maintainer-tests.out status=0
    stop_docker_authority
    /usr/bin/env -i PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C HOME=/root \
        /usr/bin/python3 -B -I -S "$fixture" >"$output" 2>&1 || status=$?
    [ "$(stat -c '%s' "$output")" -le 65536 ] \
        || fail 'Debian maintainer diagnostics exceeded their bound'
    cat "$output"
    [ "$status" -eq 0 ] || fail "Debian maintainer regression returned $status"
    printf 'DEBIAN_MAINTAINER_VM=pass fixture_sha256=%s prerm_sha256=%s source=readonly network=none docker=retired cleanup=joined\n' \
        "$(sha256sum "$fixture" | awk '{print $1}')" \
        "$(sha256sum "$VERIFY_REPO/res/DEBIAN/prerm" | awk '{print $1}')"
}

run_compiled_component_tests() {
    local work work_id load_output inspect status=0 source_before
    local archive=/mnt/rustdesk-verifier-inputs/devcheck.docker.tar.gz
    local output=$ROOT/$MODE.out source program
    local memory=536870912 cpus=2 pids=64 file_limit=16777216
    local image_id=$DEV_CHECK_IMAGE_ID image_config=$DEV_CHECK_IMAGE_CONFIG_ID role=devcheck
    local -a component_sources sources mounts=() image_arguments=(
        --archive-sha "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" --archive-size "$SIZE_DEV_CHECK_IMAGE_ARCHIVE"
        --base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}"
        --dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE" --dpkg-sha "$SHA256_DEV_CHECK_DPKG_MANIFEST"
        --cargo-sha "$SHA256_DEV_CHECK_CARGO" --rustc-sha "$SHA256_DEV_CHECK_RUSTC"
        --debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT" --security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT"
        --source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH" --manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID")
    if [ "$MODE" = libyuv-port-tests ]; then
        # The fixture compiles the whole library four times and needs 6 GiB of memory.
        memory=6442450944 cpus=4 pids=256 file_limit=268435456
        archive=/mnt/rustdesk-verifier-inputs/deb-builder.docker.tar.gz
        image_id=$DEB_BUILDER_IMAGE_ID image_config=$DEB_BUILDER_CONFIG_ID role=deb-builder
        image_arguments=(
            --archive-sha "$SHA256_DEB_BUILDER_IMAGE_ARCHIVE" --archive-size "$DEB_BUILDER_IMAGE_ARCHIVE_SIZE"
            --base "ubuntu:18.04@${SHA256_BASEIMAGE_UBUNTU_1804}"
            --dockerfile-sha "$SHA256_DEB_BUILDER_CERTIFICATION_DOCKERFILE"
            --recipe-sha "$SHA256_DEB_BUILDER_DOCKERFILE" --dpkg-sha "$SHA256_DEB_BUILDER_DPKG_MANIFEST"
            --bootstrap-image-id "$DEB_BUILDER_BOOTSTRAP_IMAGE_ID"
            --bootstrap-manifest-id "$DEB_BUILDER_BOOTSTRAP_MANIFEST_ID"
            --source-date-epoch "$SOURCE_DATE_EPOCH_PIN" --manifest-id "$DEB_BUILDER_MANIFEST_ID")
        component_sources=(scripts/test-libyuv-port.py scripts/test-libyuv-port.cc libs/scrap/build.rs
            inputs/libyuv.tar.gz)
        while IFS= read -r source; do
            component_sources+=("res/vcpkg/libyuv/$source")
        done < <(find "$VERIFY_REPO/res/vcpkg/libyuv" -mindepth 1 -maxdepth 1 -type f -printf '%f\n' | LC_ALL=C sort)
        program='import runpy,subprocess,sys; print("LIBYUV_PORT_COMPILER="+subprocess.check_output(["/usr/bin/g++-8","--version"]).decode().splitlines()[0],flush=True); sys.argv=["test-libyuv-port.py","/repo/inputs/libyuv.tar.gz"]; runpy.run_path("/repo/scripts/test-libyuv-port.py",run_name="__main__")'
    else
        component_sources=(build.py scripts/verify-debian-package-authority.py res/com.carriez.RustDesk.policy)
        program='import runpy,sys; scope=runpy.run_path("/repo/scripts/verify-debian-package-authority.py"); scope["require_native_fixture_principal"](); sys.argv=["package-checker","--repo","/repo","--self-test"]; scope["main"]()'
    fi
    sources=("$OFFLINE_IMAGE_PROVENANCE" "$ENTRY_PREFLIGHT")
    for source in "${component_sources[@]}"; do
        sources+=("$VERIFY_REPO/$source")
        mounts+=(--mount "type=bind,source=$VERIFY_REPO/$source,target=/repo/$source,readonly,bind-recursive=disabled")
    done
    source_before="$(sha256sum "${sources[@]}")"
    setpriv --reuid=4000 --regid=4000 --clear-groups /bin/bash "$ENTRY_PREFLIGHT" >/dev/null
    load_output="$(setpriv --reuid=4000 --regid=4000 --clear-groups \
        /usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
        DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
        /usr/bin/python3 -B -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
            --archive "$archive" --role "$role" --expected-id "$image_id" --config-id "$image_config" \
            "${image_arguments[@]}")" || fail 'compiled component compiler verification/load failed'
    [ "$load_output" = "loaded and verified $role $image_id" ] \
        || fail 'compiled component compiler receipt differs'
    work="$(setpriv --reuid=4000 --regid=4000 --clear-groups /usr/bin/mktemp -d "/tmp/$MODE.XXXXXXXXXX")"
    [ "$(stat -c '%u:%g:%a' "$work")" = 4000:4000:700 ] || fail 'compiled component scratch authority differs'
    work_id="$(stat -c '%d:%i' "$work")"
    CONTAINER_ID="$("$CLIENT" --host "unix://$SOCK" create \
        --pull=never --network=none --read-only --user 4000:4000 \
        --cap-drop=ALL --security-opt=no-new-privileges --security-opt=apparmor=docker-default \
        --memory="$memory" --memory-swap="$memory" --cpus="$cpus" --pids-limit="$pids" --cgroupns=private --ipc=private \
        --ulimit nofile=256:256 --ulimit core=0:0 --ulimit fsize="$file_limit:$file_limit" \
        --tmpfs /tmp:rw,noexec,nosuid,nodev,size=16m,mode=700,uid=4000,gid=4000 \
        "${mounts[@]}" \
        --mount "type=bind,source=$work,target=/work,bind-recursive=disabled" \
        --env PATH=/usr/bin:/bin --env LC_ALL=C --env HOME=/nonexistent --env TMPDIR=/work \
        --workdir /work --entrypoint /usr/bin/python3 "$image_config" -B -I -S -c \
        "$program")" \
        || fail 'cannot create the confined compiled component container'
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'compiled component container identity differs'
    inspect=$ROOT/$MODE-container.json
    "$CLIENT" --host "unix://$SOCK" inspect "$CONTAINER_ID" >"$inspect"
    /usr/bin/python3 -B -I -S - "$inspect" "$image_config" "$VERIFY_REPO" "$work" "$memory:$cpus:$pids" "${component_sources[@]}" <<'PY'
import json,sys
from pathlib import Path
container,=json.loads(Path(sys.argv[1]).read_text())
config=container["Config"]; host=container["HostConfig"]
assert container["Image"]==sys.argv[2] and config["User"]=="4000:4000"
assert config["Entrypoint"]==["/usr/bin/python3"] and not config.get("ExposedPorts")
assert host["NetworkMode"]=="none" and host["ReadonlyRootfs"] is True
memory,cpus,pids=map(int,sys.argv[5].split(":"))
assert host["Memory"]==host["MemorySwap"]==memory and host["NanoCpus"]==cpus*10**9
assert host["PidsLimit"]==pids and host["CapDrop"]==["ALL"] and not host.get("CapAdd")
assert set(host["SecurityOpt"])=={"no-new-privileges","apparmor=docker-default"}
assert host["Privileged"] is False and not host["PidMode"] and not host["UTSMode"]
assert host["IpcMode"]==host["CgroupnsMode"]=="private"
assert not host.get("Devices") and not host.get("PortBindings") and not host["PublishAllPorts"]
repo=sys.argv[3];work=sys.argv[4]
expected={"/repo/"+name:(repo+"/"+name,False) for name in sys.argv[6:]}
expected["/work"]=(work,True)
actual={mount["Destination"]:(mount["Source"],mount["RW"]) for mount in container["Mounts"] if mount["Type"]=="bind"}
assert actual==expected
assert all(mount["Type"]=="bind" or (mount["Type"]=="tmpfs" and mount["Destination"]=="/tmp") for mount in container["Mounts"])
assert set(host["Tmpfs"])=={"/tmp"}
assert set(host["Tmpfs"]["/tmp"].split(","))==set("rw,noexec,nosuid,nodev,size=16m,mode=700,uid=4000,gid=4000".split(","))
PY
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" >"$output" 2>&1 || status=$?
    [ "$(stat -c '%s' "$output")" -le 65536 ] || fail 'compiled component output exceeded its bound'
    [ "$status" -eq 0 ] \
        && [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || { tail -n 60 "$output" >&2; fail 'compiled component tests failed'; }
    if [ "$MODE" = libyuv-port-tests ]; then
        [ "$(grep -Ec '^libyuv port: ok functions=[0-9]+ identical_shapes=[0-9]+ overflows_before=[0-9]+ overflows_after=0 null_writes_before=4 null_writes_after=0 arch=x64$' "$output")" -eq 1 ] \
            && [ "$(grep -c '^LIBYUV_PORT_COMPILER=g++-8 ' "$output")" -eq 1 ] \
            && [ "$(wc -l <"$output")" -eq 2 ] || { cat "$output" >&2; fail 'libyuv port result differs'; }
    else
    [ "$(grep -Fxc 'ok  Debian package archive and production-finalizer self-tests passed' "$output")" -eq 1 ] \
        && [ "$(wc -l <"$output")" -eq 3 ] || fail 'Debian archive integration result differs'
    /usr/bin/python3 -B -I -S - "$output" <<'PY'
import json,re,sys
from pathlib import Path
lines=Path(sys.argv[1]).read_text().splitlines()
assert lines[0].startswith("DEBIAN_ELF_LOAD_RANGES=")
ranges=json.loads(lines[0].split("=",1)[1])
assert set(ranges)=={"valid","wrap-boundary","max-memory"}
for name,case in ranges.items():
 assert set(case)=={"runner_sha256","archive_sha256","native_returncode","gate"}
 assert case["native_returncode"]==(0 if name=="valid" else -11)
 assert case["gate"]==("accepted" if name=="valid" else "refused")
 assert all(re.fullmatch("[0-9a-f]{64}",case[key]) for key in ("runner_sha256","archive_sha256"))
assert lines[1].startswith("DEBIAN_PACKAGE_SELF_TEST_ARTIFACTS=")
value=json.loads(lines[1].split("=",1)[1])
assert ranges["valid"]["runner_sha256"]==value["runner_sha256"]
assert set(value)=={"fixture_archive_sha256","production_archive_sha256","runner_sha256","libraries_sha256","compiler_sha256","cli_verified_archives","maintainer_cli_cases"}
assert value["cli_verified_archives"]==2 and len(value["libraries_sha256"])==13
assert set(value["maintainer_cli_cases"])=={kind+"-"+name for kind in ("changed","missing-source") for name in ("preinst","postinst","prerm","postrm")}
for case in value["maintainer_cli_cases"].values():
 assert set(case)=={"archive_sha256","source_sha256","returncode"} and case["returncode"]==1
 assert all(re.fullmatch("[0-9a-f]{64}",case[key]) for key in ("archive_sha256","source_sha256"))
for digest in [value[name] for name in ("fixture_archive_sha256","production_archive_sha256","runner_sha256","compiler_sha256")]+list(value["libraries_sha256"].values()):
 assert re.fullmatch("[0-9a-f]{64}",digest)
PY
    fi
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    "$CLIENT" --host "unix://$SOCK" image rm "$image_config" >/dev/null
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        && [ -z "$("$CLIENT" --host "unix://$SOCK" image ls -aq)" ] || fail 'compiled component tests left Docker objects'
    setpriv --reuid=4000 --regid=4000 --clear-groups \
        /usr/bin/python3 -B -I -S "$VERIFY_REPO/scripts/verify-private-tree-closure.py" \
        --remove-empty-private-root "$work" --expected-identity "$work_id"
    [ ! -e "$work" ] && [ ! -L "$work" ] || fail 'compiled component scratch remains'
    [ "$(sha256sum "${sources[@]}")" = "$source_before" ] || fail 'compiled component source changed'
    stop_docker_authority
    cat "$output"
    if [ "$MODE" = libyuv-port-tests ]; then
        printf 'LIBYUV_PORT_TESTS_VM=pass uid=4000 gid=4000 caps=none nnp=yes image=%s avx2=%s avx512bw=%s source=readonly network=none docker=retired scratch=retired cleanup=joined\n' \
            "$image_config" "$(grep -qw avx2 /proc/cpuinfo && echo yes || echo no)" "$(grep -qw avx512bw /proc/cpuinfo && echo yes || echo no)"
    else
    printf 'DEBIAN_PACKAGE_TESTS_VM=pass uid=4000 gid=4000 caps=none nnp=yes image=%s generator_sha256=%s checker_sha256=%s source=readonly network=none docker=retired scratch=retired cleanup=joined\n' \
        "$DEV_CHECK_IMAGE_CONFIG_ID" "$(sha256sum "$VERIFY_REPO/build.py" | awk '{print $1}')" "$(sha256sum "$VERIFY_REPO/scripts/verify-debian-package-authority.py" | awk '{print $1}')"
    fi
}

mount_android_runtime_failure_output() {
    local root=/mnt/rustdesk-android-runtime-failure options
    mkdir "$root" || fail 'cannot create the Android failure-output mountpoint'
    mount -t virtiofs -o rw,nodev,nosuid,noexec rustdesk-android-runtime-failure "$root" \
        || fail 'cannot mount the Android failure-output authority'
    ANDROID_RUNTIME_FAILURE_MOUNTED=1
    options="$(findmnt -n -o OPTIONS --target "$root")" || fail 'Android failure-output mount is absent'
    for option in rw nodev nosuid noexec; do
        case ",$options," in *,$option,*) ;; *) fail "Android failure-output mount lacks $option" ;; esac
    done
    [ "$(stat -c '%u:%g:%a' "$root")" = 1000:1000:700 ] \
        && [ -z "$(find "$root" -mindepth 1 -print -quit)" ] \
        || fail 'Android failure-output root is not a fresh private authority'
}

network_inventory() {
    awk 'FNR > 1 { print FILENAME ":" $2 ":" $4 }' \
        /proc/net/tcp /proc/net/tcp6 /proc/net/udp /proc/net/udp6 2>/dev/null \
        | LC_ALL=C sort -u
}

stop_docker_authority() {
    local daemon_status=0
    [ -n "$DAEMON_PID" ] || fail 'Docker daemon identity is absent at shutdown'
    kill -TERM "$DAEMON_PID" || fail 'cannot signal the exact guest Docker daemon'
    wait "$DAEMON_PID" || daemon_status=$?
    [ "$daemon_status" -eq 0 ] || [ "$daemon_status" -eq 143 ] \
        || fail "Docker daemon shutdown returned $daemon_status"
    DAEMON_PID=
    [ ! -S "$SOCK" ] || fail 'Docker Unix socket remains after joined daemon shutdown'
    network_inventory >"$ROOT.network-after"
    cmp -s "$ROOT.network-before" "$ROOT.network-after" \
        || fail 'guest network state changed across Docker execution'
    [ ! -e /sys/class/net/docker0 ] || fail 'Docker bridge remains after shutdown'
}

run_debian_systemd_lifecycle() {
    local lifecycle_root=/var/tmp/rustdesk-systemd-lifecycle
    local extracted=$lifecycle_root/artifact-root
    local libraries=$lifecycle_root/runtime-libs
    local binary=$extracted/usr/share/rustdesk/rustdesk
    local provider=$extracted/usr/lib/rustdesk-fork/libxdo.so.3
    local archive_before artifact_before load_output stage_output stage_count stage_bytes
    local -a stage_receipt=()
    local lifecycle_network_before lifecycle_network_after

    [[ "$LIFECYCLE_ARTIFACT_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'lifecycle artifact SHA-256 is malformed'
    [[ "$LIFECYCLE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'lifecycle source commit is malformed'
    [ -f "$DEV_CHECK_ARCHIVE" ] && [ ! -L "$DEV_CHECK_ARCHIVE" ] \
        || fail 'devcheck archive is absent from read-only payload media'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$DEV_CHECK_ARCHIVE")" = \
      "4000:4000:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'devcheck archive payload metadata differs'
    [ "$(sha256sum "$DEV_CHECK_ARCHIVE" | awk '{ print $1 }')" = \
      "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'devcheck archive payload digest differs'
    [ -f "$LIFECYCLE_ARTIFACT" ] && [ ! -L "$LIFECYCLE_ARTIFACT" ] \
        || fail 'lifecycle artifact is absent from read-only payload media'
    [ "$(stat -c '%u:%g:%a:%h' -- "$LIFECYCLE_ARTIFACT")" = 4000:4000:400:1 ] \
        || fail 'lifecycle artifact payload metadata differs'
    [ "$(sha256sum "$LIFECYCLE_ARTIFACT" | awk '{ print $1 }')" = \
      "$LIFECYCLE_ARTIFACT_SHA256" ] \
        || fail 'lifecycle artifact payload digest differs'
    archive_before="$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$DEV_CHECK_ARCHIVE"):$(sha256sum "$DEV_CHECK_ARCHIVE")"
    artifact_before="$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$LIFECYCLE_ARTIFACT"):$(sha256sum "$LIFECYCLE_ARTIFACT")"

    load_output="$(
        setpriv --reuid=4000 --regid=4000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
                --archive "$DEV_CHECK_ARCHIVE" \
                --archive-sha "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
                --archive-size "$SIZE_DEV_CHECK_IMAGE_ARCHIVE" \
                --role devcheck \
                --expected-id "$DEV_CHECK_IMAGE_ID" \
                --base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}" \
                --dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE" \
                --dpkg-sha "$SHA256_DEV_CHECK_DPKG_MANIFEST" \
                --cargo-sha "$SHA256_DEV_CHECK_CARGO" \
                --rustc-sha "$SHA256_DEV_CHECK_RUSTC" \
                --debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT" \
                --security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT" \
                --source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH" \
                --config-id "$DEV_CHECK_IMAGE_CONFIG_ID" \
                --manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID"
    )" || fail 'devcheck archive verification/load failed'
    [ "$load_output" = "loaded and verified devcheck $DEV_CHECK_IMAGE_ID" ] \
        || fail "devcheck archive verification/load receipt differs: $load_output"

    mkdir -p "$extracted"
    chmod 0711 "$lifecycle_root" "$extracted"
    dpkg-deb -x "$LIFECYCLE_ARTIFACT" "$extracted" \
        || fail 'cannot extract the exact lifecycle artifact inside the guest'
    [ -f "$binary" ] && [ ! -L "$binary" ] && [ -x "$binary" ] \
        || fail 'extracted lifecycle executable is absent or ambiguous'
    chown 0:0 "$binary"
    chmod 0555 "$binary"
    [ "$(stat -c '%u:%g:%a:%h' -- "$binary")" = 0:0:555:1 ] \
        || fail 'extracted lifecycle executable metadata differs'
    [ -f "$provider" ] && [ ! -L "$provider" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$provider")" = 0:0:644:1 ] \
        || fail 'extracted private XDO provider metadata differs'
    mkdir "$libraries"
    chown 4000:4000 "$libraries"
    chmod 0700 "$libraries"

    if /bin/bash "$SYSTEMD_RUNTIME_LIBS_SCRIPT" "$binary" "$provider" "$libraries" \
        >"$lifecycle_root/root-stage.out" 2>"$lifecycle_root/root-stage.err"; then
        fail 'VM root passed runtime-library staging entry'
    fi
    [ ! -s "$lifecycle_root/root-stage.out" ] \
        || fail 'root runtime-library refusal produced standard output'
    [ "$(<"$lifecycle_root/root-stage.err")" = \
      'Debian systemd runtime-library staging refuses root execution' ] \
        || fail 'root runtime-library refusal diagnostic differs'
    if setpriv --reuid=4001 --regid=4001 --clear-groups \
        /bin/bash "$SYSTEMD_RUNTIME_LIBS_SCRIPT" "$binary" "$provider" "$libraries" \
        >"$lifecycle_root/foreign-stage.out" 2>"$lifecycle_root/foreign-stage.err"; then
        fail 'foreign principal passed runtime-library staging entry'
    fi
    [ ! -s "$lifecycle_root/foreign-stage.out" ] \
        || fail 'foreign runtime-library refusal produced standard output'
    [ "$(<"$lifecycle_root/foreign-stage.err")" = \
      'verifier-VM entry preflight: VM Docker channel metadata differs' ] \
        || fail 'foreign runtime-library refusal diagnostic differs'
    stage_output="$(
        setpriv --reuid=4000 --regid=4000 --clear-groups \
            /bin/bash "$SYSTEMD_RUNTIME_LIBS_SCRIPT" "$binary" "$provider" "$libraries"
    )" || fail 'authorized runtime-library staging failed'
    mapfile -t stage_receipt <<<"$stage_output"
    [ "${#stage_receipt[@]}" -eq 2 ] \
        && [ "${stage_receipt[0]}" = \
          "VERIFIER_VM_ENTRY_AUTHORITY=pass uid=4000 gid=4000 network=none docker=$EXPECTED_VERSION channel=guest-unix peer=pid-bound config=root-readonly daemon=vm-root" ] \
        || fail "runtime-library staging authority receipt differs: $stage_output"
    if [[ "${stage_receipt[1]}" =~ ^DEBIAN_SYSTEMD_RUNTIME_LIBS=pass\ runtime_image=$DEV_CHECK_IMAGE_CONFIG_ID\ libraries=([0-9]+)\ bytes=([0-9]+)\ input=readonly\ output=private$ ]]; then
        stage_count=${BASH_REMATCH[1]}
        stage_bytes=${BASH_REMATCH[2]}
    else
        fail "runtime-library staging result receipt differs: $stage_output"
    fi
    [ "$stage_count" -ge 60 ] && [ "$stage_count" -le 256 ] \
        && [ "$stage_bytes" -gt 0 ] && [ "$stage_bytes" -le 1073741824 ] \
        || fail 'runtime-library staging receipt bounds differ'

    chown 0:0 "$libraries" "$libraries"/*
    chmod 0444 "$libraries"/*
    chmod 0555 "$libraries"
    [ -z "$(find "$libraries" -mindepth 1 -maxdepth 1 \
        \( ! -type f -o ! -uid 0 -o ! -gid 0 -o ! -perm 0444 -o -links +1 \) -print -quit)" ] \
        || fail 'sealed runtime-library inventory differs'

    stop_docker_authority
    network_inventory >"$lifecycle_root.network-before"
    lifecycle_network_before="$(sha256sum "$lifecycle_root.network-before")"
    mount --bind "$libraries" "$libraries"
    mount -o remount,bind,ro,nodev,nosuid,noexec "$libraries"
    LIFECYCLE_LIBS_MOUNTED=1
    /bin/bash "$SYSTEMD_LIFECYCLE_SCRIPT" --release-deb \
        "$VERIFY_REPO" "$libraries" "$LIFECYCLE_ARTIFACT" \
        "$LIFECYCLE_ARTIFACT_SHA256" "$LIFECYCLE_COMMIT" \
        || fail 'installed Debian artifact lifecycle failed'
    umount "$libraries" || fail 'cannot retire the read-only runtime-library mount'
    LIFECYCLE_LIBS_MOUNTED=0
    network_inventory >"$lifecycle_root.network-after"
    lifecycle_network_after="$(sha256sum "$lifecycle_root.network-after")"
    [ "$lifecycle_network_after" = "$lifecycle_network_before" ] \
        || fail 'installed lifecycle left guest network state behind'
    [ "$archive_before" = \
      "$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$DEV_CHECK_ARCHIVE"):$(sha256sum "$DEV_CHECK_ARCHIVE")" ] \
        || fail 'devcheck archive changed across the installed lifecycle'
    [ "$artifact_before" = \
      "$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$LIFECYCLE_ARTIFACT"):$(sha256sum "$LIFECYCLE_ARTIFACT")" ] \
        || fail 'release artifact changed across the installed lifecycle'
    printf 'VERIFIER_VM_DEBIAN_SYSTEMD_LIFECYCLE=pass artifact_sha256=%s commit=%s staging_uid=4000 root=refused foreign=refused docker=retired network=none cleanup=joined\n' \
        "$LIFECYCLE_ARTIFACT_SHA256" "$LIFECYCLE_COMMIT"
}

run_dart_audit() {
    local source_root=$ROOT/dart-audit-source
    local audit_output load_output source_archive_sha source_before image_before
    local lock_sha policy_sha
    local expected_entry="VERIFIER_VM_ENTRY_AUTHORITY=pass uid=4000 gid=4000 network=none docker=$EXPECTED_VERSION channel=guest-unix peer=pid-bound config=root-readonly daemon=vm-root"
    local expected_green='VERIFY-DART-AUDIT: green — exact OSV status, telemetry, and structured results contain no unignored advisories against the pinned current Pub snapshot (R-R3/R-S11be)'

    [[ "$DART_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'focused Dart-audit source commit is malformed'
    [[ "$DART_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'focused Dart-audit source tree is malformed'
    [[ "$DART_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'focused Dart-audit source archive digest is malformed'
    [ -f "$DART_SOURCE_ARCHIVE" ] && [ ! -L "$DART_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$DART_SOURCE_ARCHIVE")" = \
             4000:4000:400:1 ] \
        || fail 'focused Dart-audit source archive metadata differs'
    source_archive_sha="$(sha256sum "$DART_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_archive_sha" = "$DART_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Dart-audit source archive digest differs'
    [ -f "$DART_AUDIT_IMAGE_ARCHIVE" ] && [ ! -L "$DART_AUDIT_IMAGE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' -- "$DART_AUDIT_IMAGE_ARCHIVE")" = \
             "4000:4000:400:1:$SIZE_DART_AUDIT_IMAGE_ARCHIVE" ] \
        || fail 'focused Dart-audit image archive metadata differs'
    [ "$(sha256sum "$DART_AUDIT_IMAGE_ARCHIVE" | awk '{ print $1 }')" = \
      "$SHA256_DART_AUDIT_IMAGE_ARCHIVE" ] \
        || fail 'focused Dart-audit image archive digest differs'
    image_before="$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$DART_AUDIT_IMAGE_ARCHIVE"):$(sha256sum "$DART_AUDIT_IMAGE_ARCHIVE")"

    rm -rf -- "$source_root"
    mkdir "$source_root"
    tar -xf "$DART_SOURCE_ARCHIVE" --no-same-owner --no-same-permissions \
        -C "$source_root" \
        || fail 'cannot extract the exact focused Dart-audit source archive'
    chmod -R u=rwX,go=rX "$source_root" \
        || fail 'cannot seal the focused Dart-audit source as root-owned read-only input'
    [ "$(sha256sum "$source_root/scripts/smoke-verifier-vm-authority-guest.sh" \
              | awk '{ print $1 }')" = \
      "$(sha256sum "${BASH_SOURCE[0]}" | awk '{ print $1 }')" ] \
        || fail 'focused Dart-audit source archive differs from its guest bootstrap'
    for source_path in \
        "$source_root/flutter/pubspec.lock" \
        "$source_root/scripts/dart-audit-ignores.txt" \
        "$source_root/scripts/dart-audit-result.py" \
        "$source_root/scripts/dart-audit.sh" \
        "$source_root/scripts/lib.sh" \
        "$source_root/scripts/offline-image-provenance.py" \
        "$source_root/scripts/pins.env" \
        "$source_root/scripts/verify-private-tree-closure.py" \
        "$source_root/scripts/verify-vm-entry-preflight.sh"; do
        [ -f "$source_path" ] && [ ! -L "$source_path" ] \
            || fail "focused Dart-audit source is absent or ambiguous: $source_path"
        [ "$(stat -c '%u:%g:%h' -- "$source_path")" = 0:0:1 ] \
            || fail "focused Dart-audit source authority differs: $source_path"
    done
    [ -z "$(find "$source_root" -mindepth 1 \( -uid 4000 -o -gid 4000 \) -print -quit)" ] \
        || fail 'focused Dart-audit extracted source is writable by the verifier principal'
    source_before="$source_archive_sha:$(sha256sum \
        "$source_root/flutter/pubspec.lock" \
        "$source_root/scripts/dart-audit-ignores.txt" \
        "$source_root/scripts/dart-audit-result.py" \
        "$source_root/scripts/dart-audit.sh" \
        "$source_root/scripts/lib.sh" \
        "$source_root/scripts/offline-image-provenance.py" \
        "$source_root/scripts/pins.env" \
        "$source_root/scripts/verify-private-tree-closure.py" \
        "$source_root/scripts/verify-vm-entry-preflight.sh")"
    lock_sha="$(sha256sum "$source_root/flutter/pubspec.lock" | awk '{ print $1 }')"
    policy_sha="$(sha256sum "$source_root/scripts/dart-audit-ignores.txt" | awk '{ print $1 }')"

    entry_output="$(
        setpriv --reuid=4000 --regid=4000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            /bin/bash "$source_root/scripts/verify-vm-entry-preflight.sh"
    )" || fail 'focused Dart-audit pre-load VM authority check failed'
    [ "$entry_output" = "$expected_entry" ] \
        || fail "focused Dart-audit pre-load authority receipt differs: $entry_output"
    load_output="$(
        setpriv --reuid=4000 --regid=4000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$source_root/scripts/offline-image-provenance.py" \
                verify-load \
                --archive "$DART_AUDIT_IMAGE_ARCHIVE" \
                --archive-sha "$SHA256_DART_AUDIT_IMAGE_ARCHIVE" \
                --archive-size "$SIZE_DART_AUDIT_IMAGE_ARCHIVE" \
                --role dart-audit \
                --expected-id "$DART_AUDIT_IMAGE_ID" \
                --base "ubuntu:18.04@${SHA256_BASEIMAGE_UBUNTU_1804}" \
                --dockerfile-sha "$SHA256_DART_AUDIT_DOCKERFILE" \
                --scanner-sha "$OSV_SCANNER_SHA256" \
                --scanner-version "$OSV_SCANNER_VERSION" \
                --scalibr-version "$OSV_SCALIBR_VERSION" \
                --scanner-commit "$OSV_SCANNER_COMMIT" \
                --scanner-built-at "$OSV_SCANNER_BUILT_AT" \
                --database-sha "$OSV_DB_PUB_SHA256" \
                --database-size "$OSV_DB_PUB_SIZE" \
                --database-capture-epoch "$OSV_DB_PUB_CAPTURE_EPOCH" \
                --database-generation "$OSV_DB_PUB_GENERATION" \
                --config-id "$DART_AUDIT_IMAGE_CONFIG_ID" \
                --manifest-id "$DART_AUDIT_IMAGE_MANIFEST_ID"
    )" || fail 'focused Dart-audit image verification/load failed'
    [ "$load_output" = "loaded and verified dart-audit $DART_AUDIT_IMAGE_ID" ] \
        || fail "focused Dart-audit image load receipt differs: $load_output"
    entry_output="$(
        setpriv --reuid=4000 --regid=4000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            /bin/bash "$source_root/scripts/verify-vm-entry-preflight.sh"
    )" || fail 'focused Dart-audit post-load VM authority check failed'
    [ "$entry_output" = "$expected_entry" ] \
        || fail "focused Dart-audit post-load authority receipt differs: $entry_output"

    if /bin/bash "$source_root/scripts/dart-audit.sh" \
        >"$ROOT/root-dart-audit.out" 2>"$ROOT/root-dart-audit.err"; then
        fail 'VM root passed the focused Dart-audit entry'
    fi
    [ ! -s "$ROOT/root-dart-audit.out" ] \
        || fail 'root focused Dart-audit refusal produced standard output'
    [ "$(<"$ROOT/root-dart-audit.err")" = \
      'dart-audit.sh: refuses host or container-root execution' ] \
        || fail 'root focused Dart-audit refusal diagnostic differs'
    if setpriv --reuid=4001 --regid=4001 --clear-groups \
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
        /bin/bash "$source_root/scripts/dart-audit.sh" \
        >"$ROOT/foreign-dart-audit.out" 2>"$ROOT/foreign-dart-audit.err"; then
        fail 'foreign principal passed the focused Dart-audit entry'
    fi
    [ ! -s "$ROOT/foreign-dart-audit.out" ] \
        || fail 'foreign focused Dart-audit refusal produced standard output'
    [ "$(<"$ROOT/foreign-dart-audit.err")" = \
      'verifier-VM entry preflight: VM Docker channel metadata differs' ] \
        || fail 'foreign focused Dart-audit refusal diagnostic differs'

    audit_output="$(
        setpriv --reuid=4000 --regid=4000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            /bin/bash "$source_root/scripts/dart-audit.sh"
    )" || fail 'focused Dart advisory scan failed'
    [ "$(grep -Fxc "$expected_entry" <<<"$audit_output")" -eq 1 ] \
        || fail 'focused Dart advisory authority receipt is absent or duplicated'
    [ "$(grep -Fxc "$expected_green" <<<"$audit_output")" -eq 1 ] \
        || fail 'focused Dart advisory green verdict is absent or duplicated'
    [ "$source_before" = "$source_archive_sha:$(sha256sum \
        "$source_root/flutter/pubspec.lock" \
        "$source_root/scripts/dart-audit-ignores.txt" \
        "$source_root/scripts/dart-audit-result.py" \
        "$source_root/scripts/dart-audit.sh" \
        "$source_root/scripts/lib.sh" \
        "$source_root/scripts/offline-image-provenance.py" \
        "$source_root/scripts/pins.env" \
        "$source_root/scripts/verify-private-tree-closure.py" \
        "$source_root/scripts/verify-vm-entry-preflight.sh")" ] \
        || fail 'focused Dart-audit source changed during execution'
    [ "$image_before" = \
      "$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$DART_AUDIT_IMAGE_ARCHIVE"):$(sha256sum "$DART_AUDIT_IMAGE_ARCHIVE")" ] \
        || fail 'focused Dart-audit image archive changed during execution'
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        || fail 'focused Dart audit left a container behind'
    "$CLIENT" --host "unix://$SOCK" image rm "$DART_AUDIT_IMAGE_CONFIG_ID" >/dev/null \
        || fail 'cannot retire the focused Dart-audit image'
    [ -z "$("$CLIENT" --host "unix://$SOCK" image ls -aq)" ] \
        || fail 'focused Dart audit left a Docker image behind'
    stop_docker_authority
    printf '%s\n' "$audit_output"
    printf 'DART_AUDIT_VM=pass commit=%s tree=%s image=%s runtime=%s lock=%s policy=%s uid=4000 gid=4000 nofile=524544 vm_network=none container_network=none root=refused foreign=refused source=readonly cleanup=joined\n' \
        "$DART_SOURCE_COMMIT" "$DART_SOURCE_TREE" "$DART_AUDIT_IMAGE_ID" \
        "$DART_AUDIT_IMAGE_CONFIG_ID" "$lock_sha" "$policy_sha"
}

run_rust_audit() {
    local inputs=/mnt/rustdesk-sealed-inputs
    local source_root=$ROOT/rust-audit-source
    local vendor=$inputs/cargo-vendor
    local vendor_config=$inputs/cargo-vendor-config.toml
    local projected_vendor=$source_root/online/cargo-vendor
    local projected_config=$source_root/online/cargo-vendor-config.toml
    local audit_output entry_output load_output source_archive_sha source_before image_before
    local input_mount_options vendor_mount_options lock_sha policy_sha
    local expected_entry="VERIFIER_VM_ENTRY_AUTHORITY=pass uid=1000 gid=1000 network=none docker=$EXPECTED_VERSION channel=guest-unix peer=pid-bound config=root-readonly daemon=vm-root"
    local expected_green='VERIFY-AUDIT: green — immutable-image cargo-audit and cargo-deny completed offline against one current pinned RustSec snapshot with exact reasoned accepts (R-R3/R-S11bf)'

    [[ "$RUST_AUDIT_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'focused Rust-audit source commit is malformed'
    [[ "$RUST_AUDIT_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'focused Rust-audit source tree is malformed'
    [[ "$RUST_AUDIT_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'focused Rust-audit source archive digest is malformed'
    [ -f "$RUST_AUDIT_SOURCE_ARCHIVE" ] && [ ! -L "$RUST_AUDIT_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$RUST_AUDIT_SOURCE_ARCHIVE")" = \
             1000:1000:400:1 ] \
        || fail 'focused Rust-audit source archive metadata differs'
    source_archive_sha="$(sha256sum "$RUST_AUDIT_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_archive_sha" = "$RUST_AUDIT_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Rust-audit source archive digest differs'
    [ -f "$RUST_AUDIT_IMAGE_ARCHIVE" ] && [ ! -L "$RUST_AUDIT_IMAGE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' -- "$RUST_AUDIT_IMAGE_ARCHIVE")" = \
             "1000:1000:400:1:$SIZE_RUST_AUDIT_IMAGE_ARCHIVE" ] \
        || fail 'focused Rust-audit image archive metadata differs'
    [ "$(sha256sum "$RUST_AUDIT_IMAGE_ARCHIVE" | awk '{ print $1 }')" = \
      "$SHA256_RUST_AUDIT_IMAGE_ARCHIVE" ] \
        || fail 'focused Rust-audit image archive digest differs'
    image_before="$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$RUST_AUDIT_IMAGE_ARCHIVE"):$(sha256sum "$RUST_AUDIT_IMAGE_ARCHIVE")"

    rm -rf -- "$source_root"
    mkdir "$source_root"
    tar -xf "$RUST_AUDIT_SOURCE_ARCHIVE" --no-same-owner --no-same-permissions \
        -C "$source_root" \
        || fail 'cannot extract the exact focused Rust-audit source archive'
    mkdir -p "$projected_vendor"
    chmod -R u=rwX,go=rX "$source_root" \
        || fail 'cannot seal the focused Rust-audit source as root-owned read-only input'
    [ "$(sha256sum "$source_root/scripts/smoke-verifier-vm-authority-guest.sh" \
              | awk '{ print $1 }')" = \
      "$(sha256sum "${BASH_SOURCE[0]}" | awk '{ print $1 }')" ] \
        || fail 'focused Rust-audit source archive differs from its guest bootstrap'
    for source_path in \
        "$source_root/Cargo.lock" \
        "$source_root/deny.toml" \
        "$source_root/scripts/audit.sh" \
        "$source_root/scripts/lib.sh" \
        "$source_root/scripts/offline-image-provenance.py" \
        "$source_root/scripts/online-input-provenance.py" \
        "$source_root/scripts/pins.env" \
        "$source_root/scripts/rust-audit-policy.py" \
        "$source_root/scripts/verify-private-tree-closure.py" \
        "$source_root/scripts/verify-vm-entry-preflight.sh"; do
        [ -f "$source_path" ] && [ ! -L "$source_path" ] \
            || fail "focused Rust-audit source is absent or ambiguous: $source_path"
        [ "$(stat -c '%u:%g:%h' -- "$source_path")" = 0:0:1 ] \
            || fail "focused Rust-audit source authority differs: $source_path"
    done
    [ -z "$(find "$source_root" -mindepth 1 \
        \( -uid 1000 -o -gid 1000 -o -perm /022 \) -print -quit)" ] \
        || fail 'focused Rust-audit extracted source is writable by the verifier principal'

    mkdir "$inputs"
    mount -t virtiofs -o ro,nodev,nosuid,noexec rustdesk-sealed-inputs "$inputs" \
        || fail 'cannot mount the sealed Rust-audit input authority'
    SEALED_INPUTS_MOUNTED=1
    input_mount_options="$(findmnt -n -o OPTIONS --target "$inputs")" \
        || fail 'sealed Rust-audit input mount is absent'
    case ",$input_mount_options," in *,ro,*) ;; *) fail 'sealed Rust-audit inputs are writable' ;; esac
    case ",$input_mount_options," in *,nodev,*) ;; *) fail 'sealed Rust-audit inputs permit devices' ;; esac
    case ",$input_mount_options," in *,nosuid,*) ;; *) fail 'sealed Rust-audit inputs permit set-user-ID execution' ;; esac
    case ",$input_mount_options," in *,noexec,*) ;; *) fail 'sealed Rust-audit inputs permit direct execution' ;; esac
    [ -d "$vendor" ] && [ ! -L "$vendor" ] \
        && [ "$(stat -c '%u:%g:%a' -- "$vendor")" = 1000:1000:500 ] \
        || fail 'sealed Rust-audit Cargo vendor root metadata differs'
    [ -f "$vendor_config" ] && [ ! -L "$vendor_config" ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' -- "$vendor_config")" = \
             "1000:1000:400:1:$SIZE_CARGO_VENDOR_CONFIG" ] \
        && [ "$(sha256sum "$vendor_config" | awk '{ print $1 }')" = \
             "$SHA256_CARGO_VENDOR_CONFIG" ] \
        || fail 'sealed Rust-audit Cargo vendor configuration differs'
    install -o 0 -g 0 -m 0444 -- "$vendor_config" "$projected_config" \
        || fail 'cannot stage the immutable Rust-audit Cargo vendor configuration'
    mount --bind "$vendor" "$projected_vendor" \
        || fail 'cannot project the sealed Rust-audit Cargo vendor closure'
    RUST_AUDIT_VENDOR_MOUNTED=1
    mount -o remount,bind,ro,nodev,nosuid,noexec "$projected_vendor" \
        || fail 'cannot seal the projected Rust-audit Cargo vendor closure'
    vendor_mount_options="$(findmnt -n -o OPTIONS --target "$projected_vendor")" \
        || fail 'projected Rust-audit Cargo vendor mount is absent'
    case ",$vendor_mount_options," in *,ro,*) ;; *) fail 'projected Rust-audit Cargo vendor is writable' ;; esac
    case ",$vendor_mount_options," in *,nodev,*) ;; *) fail 'projected Rust-audit Cargo vendor permits devices' ;; esac
    case ",$vendor_mount_options," in *,nosuid,*) ;; *) fail 'projected Rust-audit Cargo vendor permits set-user-ID execution' ;; esac
    case ",$vendor_mount_options," in *,noexec,*) ;; *) fail 'projected Rust-audit Cargo vendor permits execution' ;; esac

    source_before="$source_archive_sha:$(sha256sum \
        "$source_root/Cargo.lock" \
        "$source_root/deny.toml" \
        "$source_root/scripts/audit.sh" \
        "$source_root/scripts/lib.sh" \
        "$source_root/scripts/offline-image-provenance.py" \
        "$source_root/scripts/online-input-provenance.py" \
        "$source_root/scripts/pins.env" \
        "$source_root/scripts/rust-audit-policy.py" \
        "$source_root/scripts/verify-private-tree-closure.py" \
        "$source_root/scripts/verify-vm-entry-preflight.sh" \
        "$projected_config")"
    lock_sha="$(sha256sum "$source_root/Cargo.lock" | awk '{ print $1 }')"
    policy_sha="$(sha256sum "$source_root/deny.toml" | awk '{ print $1 }')"

    entry_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            /bin/bash "$source_root/scripts/verify-vm-entry-preflight.sh"
    )" || fail 'focused Rust-audit pre-load VM authority check failed'
    [ "$entry_output" = "$expected_entry" ] \
        || fail "focused Rust-audit pre-load authority receipt differs: $entry_output"
    load_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$source_root/scripts/offline-image-provenance.py" \
                verify-load \
                --archive "$RUST_AUDIT_IMAGE_ARCHIVE" \
                --archive-sha "$SHA256_RUST_AUDIT_IMAGE_ARCHIVE" \
                --archive-size "$SIZE_RUST_AUDIT_IMAGE_ARCHIVE" \
                --role rust-audit \
                --expected-id "$RUST_AUDIT_IMAGE_ID" \
                --base "rust:${RUST_AUDIT_RUST_VERSION}-bookworm@${RUST_AUDIT_BASE_IMAGE_DIGEST}" \
                --dockerfile-sha "$SHA256_RUST_AUDIT_DOCKERFILE" \
                --rust-version "$RUST_AUDIT_RUST_VERSION" \
                --rustc-version "$RUST_AUDIT_RUSTC_VERSION" \
                --cargo-audit-version "$CARGO_AUDIT_VERSION" \
                --cargo-deny-version "$CARGO_DENY_VERSION" \
                --cargo-audit-tag-object "$CARGO_AUDIT_TAG_OBJECT" \
                --cargo-audit-source-commit "$CARGO_AUDIT_SOURCE_COMMIT" \
                --cargo-audit-source-tree "$CARGO_AUDIT_SOURCE_TREE" \
                --cargo-audit-source-archive-sha "$SHA256_CARGO_AUDIT_SOURCE_ARCHIVE" \
                --cargo-audit-signing-key-fingerprint "$CARGO_AUDIT_SIGNING_KEY_FINGERPRINT" \
                --cargo-deny-tag-object "$CARGO_DENY_TAG_OBJECT" \
                --cargo-deny-source-commit "$CARGO_DENY_SOURCE_COMMIT" \
                --cargo-deny-source-tree "$CARGO_DENY_SOURCE_TREE" \
                --cargo-deny-source-archive-sha "$SHA256_CARGO_DENY_SOURCE_ARCHIVE" \
                --cargo-audit-sha "$SHA256_RUST_AUDIT_CARGO_AUDIT" \
                --cargo-deny-sha "$SHA256_RUST_AUDIT_CARGO_DENY" \
                --advisory-db-sha "$ADVISORY_DB_COMMIT" \
                --advisory-db-epoch "$ADVISORY_DB_COMMIT_EPOCH" \
                --config-id "$RUST_AUDIT_IMAGE_CONFIG_ID" \
                --manifest-id "$RUST_AUDIT_IMAGE_MANIFEST_ID"
    )" || fail 'focused Rust-audit image verification/load failed'
    [ "$load_output" = "loaded and verified rust-audit $RUST_AUDIT_IMAGE_ID" ] \
        || fail "focused Rust-audit image load receipt differs: $load_output"
    entry_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            /bin/bash "$source_root/scripts/verify-vm-entry-preflight.sh"
    )" || fail 'focused Rust-audit post-load VM authority check failed'
    [ "$entry_output" = "$expected_entry" ] \
        || fail "focused Rust-audit post-load authority receipt differs: $entry_output"

    if /bin/bash "$source_root/scripts/audit.sh" \
        >"$ROOT/root-rust-audit.out" 2>"$ROOT/root-rust-audit.err"; then
        fail 'VM root passed the focused Rust-audit entry'
    fi
    [ ! -s "$ROOT/root-rust-audit.out" ] \
        || fail 'root focused Rust-audit refusal produced standard output'
    [ "$(<"$ROOT/root-rust-audit.err")" = \
      'audit.sh: refuses host or container-root execution' ] \
        || fail 'root focused Rust-audit refusal diagnostic differs'
    if setpriv --reuid=4001 --regid=4001 --clear-groups \
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
        /bin/bash "$source_root/scripts/audit.sh" \
        >"$ROOT/foreign-rust-audit.out" 2>"$ROOT/foreign-rust-audit.err"; then
        fail 'foreign principal passed the focused Rust-audit entry'
    fi
    [ ! -s "$ROOT/foreign-rust-audit.out" ] \
        || fail 'foreign focused Rust-audit refusal produced standard output'
    [ "$(<"$ROOT/foreign-rust-audit.err")" = \
      'verifier-VM entry preflight: VM Docker channel metadata differs' ] \
        || fail 'foreign focused Rust-audit refusal diagnostic differs'

    audit_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            /bin/bash "$source_root/scripts/audit.sh"
    )" || fail 'focused Rust advisory scan failed'
    [ "$(grep -Fxc "$expected_entry" <<<"$audit_output")" -eq 1 ] \
        || fail 'focused Rust advisory authority receipt is absent or duplicated'
    [ "$(grep -Fxc "$expected_green" <<<"$audit_output")" -eq 1 ] \
        || fail 'focused Rust advisory green verdict is absent or duplicated'
    [ "$(grep -Fxc "verified subtree $SHA256_CARGO_VENDOR_CLOSURE_V1" <<<"$audit_output")" -eq 2 ] \
        || fail 'focused Rust advisory vendor pre/post receipts are absent or duplicated'
    [ "$source_before" = "$source_archive_sha:$(sha256sum \
        "$source_root/Cargo.lock" \
        "$source_root/deny.toml" \
        "$source_root/scripts/audit.sh" \
        "$source_root/scripts/lib.sh" \
        "$source_root/scripts/offline-image-provenance.py" \
        "$source_root/scripts/online-input-provenance.py" \
        "$source_root/scripts/pins.env" \
        "$source_root/scripts/rust-audit-policy.py" \
        "$source_root/scripts/verify-private-tree-closure.py" \
        "$source_root/scripts/verify-vm-entry-preflight.sh" \
        "$projected_config")" ] \
        || fail 'focused Rust-audit source changed during execution'
    [ "$image_before" = \
      "$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$RUST_AUDIT_IMAGE_ARCHIVE"):$(sha256sum "$RUST_AUDIT_IMAGE_ARCHIVE")" ] \
        || fail 'focused Rust-audit image archive changed during execution'
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        || fail 'focused Rust audit left a container behind'
    "$CLIENT" --host "unix://$SOCK" image rm "$RUST_AUDIT_IMAGE_CONFIG_ID" >/dev/null \
        || fail 'cannot retire the focused Rust-audit image'
    [ -z "$("$CLIENT" --host "unix://$SOCK" image ls -aq)" ] \
        || fail 'focused Rust audit left a Docker image behind'
    stop_docker_authority
    umount "$projected_vendor" \
        || fail 'cannot retire the projected Rust-audit Cargo vendor mount'
    RUST_AUDIT_VENDOR_MOUNTED=0
    umount "$inputs" || fail 'cannot retire the sealed Rust-audit input mount'
    SEALED_INPUTS_MOUNTED=0
    printf '%s\n' "$audit_output"
    printf 'RUST_AUDIT_VM=pass commit=%s tree=%s image=%s runtime=%s lock=%s policy=%s vendor=%s uid=1000 gid=1000 nofile=524544 vm_network=none container_network=none root=refused foreign=refused source=readonly vendor_input=readonly-landlocked scanner_root=readonly caps=none nnp=on cleanup=joined\n' \
        "$RUST_AUDIT_SOURCE_COMMIT" "$RUST_AUDIT_SOURCE_TREE" \
        "$RUST_AUDIT_IMAGE_ID" "$RUST_AUDIT_IMAGE_CONFIG_ID" \
        "$lock_sha" "$policy_sha" "$SHA256_CARGO_VENDOR_CLOSURE_V1"
}

run_apple_conform() {
    local inputs=/mnt/rustdesk-sealed-inputs
    local source_root=$ROOT/apple-conform-source
    local vendor=$inputs/cargo-vendor
    local vendor_config=$inputs/cargo-vendor-config.toml
    local image_archive=$inputs/verifier-images/apple-check.docker.tar.gz
    local private_vendor_parent=$ROOT/apple-conform-vendor
    local private_vendor=$private_vendor_parent/subtree
    local private_image=$ROOT/apple-check.docker.tar.gz
    local projected_vendor=$source_root/online/cargo-vendor
    local projected_config=$source_root/online/cargo-vendor-config.toml
    local output=$ROOT/apple-conform.out
    local source_archive_sha source_tree_after input_mount_options vendor_mount_options
    local image_before load_output entry_output conform_status=0
    local expected_entry="VERIFIER_VM_ENTRY_AUTHORITY=pass uid=4000 gid=4000 network=none docker=$EXPECTED_VERSION channel=guest-unix peer=pid-bound config=root-readonly daemon=vm-root"
    local -a image_spec
    local -a conform_statuses
    local -a conform_arguments=()
    if [ "$APPLE_CURSOR_ONLY" -eq 1 ]; then
        conform_arguments=(--cursor-compile)
    elif [ "$APPLE_FILE_MODE_ONLY" -eq 1 ]; then
        conform_arguments=(--file-mode-compile)
    fi
    printf 'APPLE_CHECK_STAGE=source-admission cursor_only=%s\n' "$APPLE_CURSOR_ONLY"

    [[ "$APPLE_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Apple-conformance source commit is malformed'
    [[ "$APPLE_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Apple-conformance source tree is malformed'
    [[ "$APPLE_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Apple-conformance source archive digest is malformed'
    [ -f "$APPLE_SOURCE_ARCHIVE" ] && [ ! -L "$APPLE_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$APPLE_SOURCE_ARCHIVE")" = \
             4000:4000:400:1 ] \
        || fail 'Apple-conformance source archive metadata differs'
    source_archive_sha="$(sha256sum "$APPLE_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_archive_sha" = "$APPLE_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Apple-conformance source archive digest differs'

    rm -rf -- "$source_root" "$private_vendor_parent" "$private_image"
    mkdir "$source_root"
    tar -xf "$APPLE_SOURCE_ARCHIVE" --no-same-owner --no-same-permissions \
        -C "$source_root" \
        || fail 'cannot extract the exact Apple-conformance source archive'
    [ -z "$(find "$source_root" -mindepth 1 ! -type d ! -type f ! -type l -print -quit)" ] \
        || fail 'Apple-conformance source archive contains a special entry'
    /usr/bin/git -c init.defaultBranch=master -C "$source_root" init -q \
        || fail 'cannot create the sealed Apple-conformance source index'
    mkdir -p "$projected_vendor"
    install -o 0 -g 0 -m 0444 -- "$vendor_config" "$projected_config" 2>/dev/null \
        && fail 'sealed Apple inputs became reachable before their authority mount'
    [ "$(sha256sum "$source_root/scripts/smoke-verifier-vm-authority-guest.sh" \
              | awk '{ print $1 }')" = \
      "$(sha256sum "${BASH_SOURCE[0]}" | awk '{ print $1 }')" ] \
        || fail 'Apple-conformance source archive differs from its guest bootstrap'
    chmod -R u=rwX,go=rX "$source_root" \
        || fail 'cannot seal the Apple-conformance source as read-only input'
    [ -z "$(find "$source_root" -mindepth 1 \
        \( -uid 4000 -o -gid 4000 -o -perm /022 \) -print -quit)" ] \
        || fail 'Apple-conformance source is writable by the verifier principal'
    /usr/bin/git -C "$source_root" add -f -- . \
        || fail 'cannot index the sealed Apple-conformance source'
    [ "$(/usr/bin/git -C "$source_root" write-tree)" = "$APPLE_SOURCE_TREE" ] \
        || fail 'Apple-conformance source archive tree differs from the admitted commit'
    chmod -R u=rwX,go=rX "$source_root/.git" \
        || fail 'cannot expose read-only Apple-conformance Git metadata'
    if ! /usr/bin/git -c "safe.directory=$source_root" -C "$source_root" \
        diff-files --quiet --ignore-submodules --; then
        /usr/bin/git -c "safe.directory=$source_root" -C "$source_root" \
            diff-files --name-status --ignore-submodules -- | sed -n '1,30p' >&2
        /usr/bin/git -c "safe.directory=$source_root" -C "$source_root" \
            diff-files --raw --no-abbrev -- .cargo/config.toml >&2
        /usr/bin/git -c "safe.directory=$source_root" -C "$source_root" \
            diff-files -- .cargo/config.toml | sed -n '1,40p' >&2
        stat -c 'Apple source file metadata: %a %s %n' \
            "$source_root/.cargo/config.toml" >&2
        fail 'Apple-conformance source differs from its index after sealing'
    fi

    printf 'APPLE_CHECK_STAGE=sealed-input-mount cursor_only=%s\n' "$APPLE_CURSOR_ONLY"
    mkdir "$inputs"
    mount -t virtiofs -o ro,nodev,nosuid,noexec rustdesk-sealed-inputs "$inputs" \
        || fail 'cannot mount the sealed Apple-conformance input authority'
    SEALED_INPUTS_MOUNTED=1
    input_mount_options="$(findmnt -n -o OPTIONS --target "$inputs")" \
        || fail 'sealed Apple-conformance input mount is absent'
    case ",$input_mount_options," in *,ro,*) ;; *) fail 'sealed Apple inputs are writable' ;; esac
    case ",$input_mount_options," in *,nodev,*) ;; *) fail 'sealed Apple inputs permit devices' ;; esac
    case ",$input_mount_options," in *,nosuid,*) ;; *) fail 'sealed Apple inputs permit set-user-ID execution' ;; esac
    case ",$input_mount_options," in *,noexec,*) ;; *) fail 'sealed Apple inputs permit direct execution' ;; esac
    [ -d "$vendor" ] && [ ! -L "$vendor" ] \
        && [ "$(stat -c '%u:%g:%a' -- "$vendor")" = 1000:1000:500 ] \
        || fail 'sealed Apple Cargo vendor root metadata differs'
    [ -f "$vendor_config" ] && [ ! -L "$vendor_config" ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' -- "$vendor_config")" = \
             "1000:1000:400:1:$SIZE_CARGO_VENDOR_CONFIG" ] \
        && [ "$(sha256sum "$vendor_config" | awk '{ print $1 }')" = \
             "$SHA256_CARGO_VENDOR_CONFIG" ] \
        || fail 'sealed Apple Cargo vendor configuration differs'
    [ -f "$image_archive" ] && [ ! -L "$image_archive" ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' -- "$image_archive")" = \
             "1000:1000:400:1:$SIZE_APPLE_CHECK_IMAGE_ARCHIVE" ] \
        && [ "$(sha256sum "$image_archive" | awk '{ print $1 }')" = \
             "$SHA256_APPLE_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'sealed Apple verifier image archive differs'
    image_before="$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$image_archive"):$(sha256sum "$image_archive")"

    printf 'APPLE_CHECK_STAGE=private-vendor-copy cursor_only=%s\n' "$APPLE_CURSOR_ONLY"
    mkdir -m 0700 "$private_vendor_parent"
    cp -a --reflink=never -- "$vendor" "$private_vendor" \
        || fail 'cannot stage the verifier-owned Apple Cargo vendor input'
    chown -R 4000:4000 "$private_vendor_parent" \
        || fail 'cannot assign the Apple Cargo vendor input to the verifier principal'
    [ "$(stat -c '%u:%g:%a' -- "$private_vendor_parent" "$private_vendor")" = \
      $'4000:4000:700\n4000:4000:500' ] \
        || fail 'private Apple Cargo vendor input metadata differs'
    install -o 0 -g 0 -m 0444 -- "$vendor_config" "$projected_config" \
        || fail 'cannot stage the immutable Apple Cargo vendor configuration'
    mount --bind "$private_vendor" "$projected_vendor" \
        || fail 'cannot project the private Apple Cargo vendor snapshot'
    APPLE_VENDOR_MOUNTED=1
    mount -o remount,bind,ro,nodev,nosuid,noexec "$projected_vendor" \
        || fail 'cannot seal the projected Apple Cargo vendor snapshot'
    vendor_mount_options="$(findmnt -n -o OPTIONS --target "$projected_vendor")" \
        || fail 'projected Apple Cargo vendor mount is absent'
    case ",$vendor_mount_options," in *,ro,*) ;; *) fail 'projected Apple Cargo vendor is writable' ;; esac
    case ",$vendor_mount_options," in *,nodev,*) ;; *) fail 'projected Apple Cargo vendor permits devices' ;; esac
    case ",$vendor_mount_options," in *,nosuid,*) ;; *) fail 'projected Apple Cargo vendor permits set-user-ID execution' ;; esac
    case ",$vendor_mount_options," in *,noexec,*) ;; *) fail 'projected Apple Cargo vendor permits execution' ;; esac
    install -o 4000 -g 4000 -m 0400 -- "$image_archive" "$private_image" \
        || fail 'cannot stage the verifier-owned Apple image archive'
    [ "$(sha256sum "$private_image" | awk '{ print $1 }')" = \
      "$SHA256_APPLE_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'private Apple image archive differs after staging'

    entry_output="$(
        setpriv --reuid=4000 --regid=4000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            /bin/bash "$source_root/scripts/verify-vm-entry-preflight.sh"
    )" || fail 'Apple-conformance pre-load VM authority check failed'
    [ "$entry_output" = "$expected_entry" ] \
        || fail "Apple-conformance pre-load authority receipt differs: $entry_output"
    image_spec=(
        --role apple-check
        --expected-id "$APPLE_CHECK_IMAGE_ID"
        --base "rd-devcheck@${DEV_CHECK_IMAGE_ID}"
        --base-manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID"
        --devcheck-base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}"
        --devcheck-dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE"
        --devcheck-debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT"
        --devcheck-security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT"
        --devcheck-source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH"
        --dockerfile-sha "$SHA256_APPLE_CHECK_DOCKERFILE"
        --source-date-epoch "$APPLE_CHECK_SOURCE_DATE_EPOCH"
        --release-helper-sha "$SHA256_APPLE_TOOLCHAIN_RELEASE_HELPER"
        --provenance-helper-sha "$SHA256_APPLE_TOOLCHAIN_PROVENANCE_HELPER"
        --rust-version "$APPLE_RUST_RELEASE_VERSION"
        --release-date "$APPLE_RUST_RELEASE_DATE"
        --signing-fingerprint "$APPLE_RUST_RELEASE_SIGNING_FINGERPRINT"
        --release-public-key-sha "$SHA256_APPLE_RUST_RELEASE_PUBLIC_KEY"
        --release-manifest-sha "$SHA256_APPLE_RUST_RELEASE_MANIFEST"
        --release-manifest-signature-sha "$SHA256_APPLE_RUST_RELEASE_MANIFEST_SIGNATURE"
        --rustc-host-sha "$SHA256_APPLE_RUSTC_HOST_COMPONENT"
        --cargo-host-sha "$SHA256_APPLE_CARGO_HOST_COMPONENT"
        --rust-std-host-sha "$SHA256_APPLE_RUST_STD_HOST_COMPONENT"
        --rust-std-aarch64-darwin-sha "$SHA256_APPLE_RUST_STD_AARCH64_DARWIN_COMPONENT"
        --rust-std-x86-64-darwin-sha "$SHA256_APPLE_RUST_STD_X86_64_DARWIN_COMPONENT"
        --rust-std-aarch64-ios-sha "$SHA256_APPLE_RUST_STD_AARCH64_IOS_COMPONENT"
        --cargo-sha "$SHA256_APPLE_CHECK_CARGO"
        --rustc-sha "$SHA256_APPLE_CHECK_RUSTC"
        --dpkg-sha "$SHA256_APPLE_CHECK_DPKG_MANIFEST"
        --toolchain-tree-sha "$APPLE_TOOLCHAIN_TREE_SHA256"
        --toolchain-files "$APPLE_TOOLCHAIN_FILES"
        --toolchain-directories "$APPLE_TOOLCHAIN_DIRECTORIES"
        --toolchain-content-bytes "$APPLE_TOOLCHAIN_CONTENT_BYTES"
        --config-id "$APPLE_CHECK_IMAGE_CONFIG_ID"
        --manifest-id "$APPLE_CHECK_IMAGE_MANIFEST_ID"
    )
    printf 'APPLE_CHECK_STAGE=image-verification-load cursor_only=%s\n' "$APPLE_CURSOR_ONLY"
    load_output="$(
        setpriv --reuid=4000 --regid=4000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$source_root/scripts/offline-image-provenance.py" \
                verify-load \
                --archive "$private_image" \
                --archive-sha "$SHA256_APPLE_CHECK_IMAGE_ARCHIVE" \
                --archive-size "$SIZE_APPLE_CHECK_IMAGE_ARCHIVE" \
                "${image_spec[@]}"
    )" || fail 'Apple verifier image verification/load failed'
    [ "$load_output" = "loaded and verified apple-check $APPLE_CHECK_IMAGE_ID" ] \
        || fail "Apple verifier image load receipt differs: $load_output"

    if /bin/bash "$source_root/scripts/apple-conform-check.sh" "${conform_arguments[@]}" \
        >"$ROOT/root-apple-conform.out" 2>"$ROOT/root-apple-conform.err"; then
        fail 'VM root passed the Apple-conformance entry'
    fi
    [ ! -s "$ROOT/root-apple-conform.out" ] \
        || fail 'root Apple-conformance refusal produced standard output'
    [ "$(<"$ROOT/root-apple-conform.err")" = \
      'apple-conform-check refuses host or container-root execution' ] \
        || fail 'root Apple-conformance refusal diagnostic differs'
    if setpriv --reuid=4001 --regid=4001 --clear-groups \
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
        /bin/bash "$source_root/scripts/apple-conform-check.sh" "${conform_arguments[@]}" \
        >"$ROOT/foreign-apple-conform.out" 2>"$ROOT/foreign-apple-conform.err"; then
        fail 'foreign principal passed the Apple-conformance entry'
    fi
    [ ! -s "$ROOT/foreign-apple-conform.out" ] \
        || fail 'foreign Apple-conformance refusal produced standard output'
    [ "$(<"$ROOT/foreign-apple-conform.err")" = \
      'verifier-VM entry preflight: VM Docker channel metadata differs' ] \
        || fail 'foreign Apple-conformance refusal diagnostic differs'
    if setpriv --reuid=4000 --regid=4000 --clear-groups \
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
        DOCKER_HOST=unix:///tmp/forbidden-docker.sock \
        /bin/bash "$source_root/scripts/apple-conform-check.sh" "${conform_arguments[@]}" \
        >"$ROOT/caller-apple-conform.out" 2>"$ROOT/caller-apple-conform.err"; then
        fail 'caller Docker authority passed the Apple-conformance entry'
    fi
    [ ! -s "$ROOT/caller-apple-conform.out" ] \
        || fail 'caller-authority Apple-conformance refusal produced standard output'
    [ "$(<"$ROOT/caller-apple-conform.err")" = \
      'FATAL: caller DOCKER_HOST authority is forbidden' ] \
        || fail 'caller-authority Apple-conformance refusal diagnostic differs'

    printf 'APPLE_CHECK_STAGE=workload cursor_only=%s\n' "$APPLE_CURSOR_ONLY"
    set +e
    setpriv --reuid=4000 --regid=4000 --clear-groups \
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
        /bin/bash "$source_root/scripts/apple-conform-check.sh" "${conform_arguments[@]}" \
        2>&1 | (
            set +o posix
            ulimit -f 6144 || exit 1
            exec /usr/bin/tee -- "$output"
        )
    conform_statuses=("${PIPESTATUS[@]}")
    set -e
    [ "${#conform_statuses[@]}" -eq 2 ] && [ "${conform_statuses[1]}" -eq 0 ] \
        || fail 'Apple-conformance live output capture failed'
    conform_status=${conform_statuses[0]}
    printf 'APPLE_CHECK_STAGE=workload-finished cursor_only=%s status=%s\n' \
        "$APPLE_CURSOR_ONLY" "$conform_status"
    [ "$(stat -c '%s' -- "$output")" -le 6291456 ] \
        || fail 'Apple-conformance output exceeds its bound'
    [ "$conform_status" -eq 0 ] \
        || { tail -n 240 "$output" >&2; fail "Apple conformance exited with status $conform_status"; }
    if [ "$APPLE_CURSOR_ONLY" -eq 0 ]; then
        [ "$(grep -Fxc 'MACOS_FILE_MODE_COMPONENT_COMPILE=pass targets=2 cases=7 negatives=14 libc=root-locked parser=syn sdk_shim=none linking=not-run native=false cleanup=joined' "$output")" -eq 1 ] \
            || fail 'macOS file-mode component compiler receipt differs'
        for target in aarch64-apple-darwin x86_64-apple-darwin; do
            [ "$(grep -Ec "^MACOS_FILE_MODE_COMPILE_TARGET=pass target=$target cases=7 negatives=7 metadata_bytes=[1-9][0-9]* metadata_sha256=[0-9a-f]{64} fixture_sha256=[0-9a-f]{64} lock_sha256=[0-9a-f]{64} dependencies_sha256=[0-9a-f]{64} native=false$" "$output")" -eq 1 ] \
                || fail "macOS file-mode compiler metadata receipt differs: $target"
            for case in config transfer paste placeholder config_fixed paste_fixed placeholder_fixed; do
                local code=E0617
                [[ "$case" != *_fixed ]] || code=E0308
                [ "$(grep -Ec "^MACOS_FILE_MODE_NEGATIVE=pass target=$target case=$case code=$code status=101 source_sha256=[0-9a-f]{64} compiler_log_sha256=[0-9a-f]{64}$" "$output")" -eq 1 ] \
                    || fail "macOS file-mode negative compiler receipt differs: $target $case"
            done
        done
    fi
    if [ "$APPLE_CURSOR_ONLY" -eq 1 ]; then
        [ "$(grep -Fxc '== apple-cursor-compile PASS ==' "$output")" -eq 1 ] \
            || fail 'macOS cursor compile pass verdict is absent or duplicated'
        [ "$(grep -Fxc 'MACOS_CURSOR_COMPONENT_COMPILE=pass targets=2 bindings=real protobuf=generated sdk_shim=none linking=not-run native=false cleanup=joined' "$output")" -eq 1 ] \
            || fail 'macOS cursor component compiler receipt differs'
        for target in aarch64-apple-darwin x86_64-apple-darwin; do
            [ "$(grep -Ec "^MACOS_CURSOR_COMPILE_TARGET=pass target=$target metadata_bytes=[1-9][0-9]* metadata_sha256=[0-9a-f]{64} compiler_log_sha256=[0-9a-f]{64} fixture_sha256=[0-9a-f]{64} lock_sha256=[0-9a-f]{64} dependencies_sha256=[0-9a-f]{64} native=false$" "$output")" -eq 1 ] \
                || fail "macOS cursor compiler metadata receipt differs: $target"
        done
    elif [ "$APPLE_FILE_MODE_ONLY" -eq 1 ]; then
        [ "$(grep -Fxc '== apple-file-mode-compile PASS ==' "$output")" -eq 1 ] \
            || fail 'macOS file-mode compile pass verdict is absent or duplicated'
    else
        [ "$(grep -Fxc '== apple-conform-check PASS ==' "$output")" -eq 1 ] \
            || { tail -n 240 "$output" >&2; fail 'Apple-conformance pass verdict is absent or duplicated'; }
        [ "$(grep -Fxc '  targets: aarch64-apple-darwin x86_64-apple-darwin aarch64-apple-ios' "$output")" -eq 1 ] \
            || fail 'Apple-conformance target matrix receipt differs'
        [ "$(grep -Fc 'hbb_common workspace anchor compiled cleanly' "$output")" -eq 3 ] \
            || { tail -n 240 "$output" >&2; fail 'Apple-conformance workspace-anchor receipts differ'; }
    fi
    [ "$(grep -Fxc "$expected_entry" "$output")" -eq 1 ] \
        || fail 'Apple-conformance VM authority receipt is absent or duplicated'
    source_tree_after="$(/usr/bin/git -c "safe.directory=$source_root" \
        -C "$source_root" write-tree)" \
        || fail 'cannot re-evaluate the Apple-conformance source tree'
    if [ "$source_tree_after" != "$APPLE_SOURCE_TREE" ] \
        || ! /usr/bin/git -c "safe.directory=$source_root" -C "$source_root" \
             diff-files --quiet --ignore-submodules --; then
        sed -n '/^== (3) cross-compile coherence matrix/,/^== Apple desktop port-forward mapping conformance/p' \
            "$output" | sed -n '1,80p' >&2
        printf 'Apple-conformance source trees: expected=%s after=%s\n' \
            "$APPLE_SOURCE_TREE" "$source_tree_after" >&2
        /usr/bin/git -c "safe.directory=$source_root" -C "$source_root" \
            diff-files --name-status --ignore-submodules -- | sed -n '1,30p' >&2
        fail 'Apple-conformance source changed during execution'
    fi
    [ "$image_before" = \
      "$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$image_archive"):$(sha256sum "$image_archive")" ] \
        || fail 'sealed Apple image archive changed during execution'
    [ "$(sha256sum "$private_image" | awk '{ print $1 }')" = \
      "$SHA256_APPLE_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'private Apple image archive changed during execution'
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        || fail 'Apple conformance left a container behind'
    "$CLIENT" --host "unix://$SOCK" image rm "$APPLE_CHECK_IMAGE_CONFIG_ID" >/dev/null \
        || fail 'cannot retire the Apple verifier image'
    [ -z "$("$CLIENT" --host "unix://$SOCK" image ls -aq)" ] \
        || fail 'Apple conformance left a Docker image behind'
    stop_docker_authority
    umount "$projected_vendor" \
        || fail 'cannot retire the projected Apple Cargo vendor snapshot'
    APPLE_VENDOR_MOUNTED=0
    umount "$inputs" || fail 'cannot retire the sealed Apple input mount'
    SEALED_INPUTS_MOUNTED=0
    printf '%s\n' "$load_output"
    if [ "$APPLE_CURSOR_ONLY" -eq 1 ]; then
        printf 'APPLE_CURSOR_COMPILE_VM=pass commit=%s tree=%s targets=2 image=%s runtime=%s vendor=%s uid=4000 gid=4000 nofile=524544 vm_network=none container_network=none root=refused foreign=refused caller=refused source=exact-pushed-readonly inputs=readonly-landlocked evidence=component-compile-not-native cleanup=joined\n' \
            "$APPLE_SOURCE_COMMIT" "$APPLE_SOURCE_TREE" \
            "$APPLE_CHECK_IMAGE_ID" "$APPLE_CHECK_IMAGE_CONFIG_ID" "$SHA256_CARGO_VENDOR_CLOSURE_V1"
    elif [ "$APPLE_FILE_MODE_ONLY" -eq 1 ]; then
        printf 'APPLE_FILE_MODE_COMPILE_VM=pass commit=%s tree=%s targets=2 cases=7 negatives=14 image=%s runtime=%s vendor=%s uid=4000 gid=4000 nofile=524544 vm_network=none container_network=none root=refused foreign=refused caller=refused source=exact-pushed-readonly inputs=readonly-landlocked evidence=component-compile-not-native cleanup=joined\n' \
            "$APPLE_SOURCE_COMMIT" "$APPLE_SOURCE_TREE" \
            "$APPLE_CHECK_IMAGE_ID" "$APPLE_CHECK_IMAGE_CONFIG_ID" "$SHA256_CARGO_VENDOR_CLOSURE_V1"
    else
        printf 'APPLE_CONFORM_VM=pass commit=%s tree=%s targets=3 image=%s runtime=%s vendor=%s uid=4000 gid=4000 nofile=524544 vm_network=none container_network=none root=refused foreign=refused caller=refused source=exact-pushed-readonly inputs=readonly-landlocked evidence=source-conformance-not-native cleanup=joined\n' \
            "$APPLE_SOURCE_COMMIT" "$APPLE_SOURCE_TREE" \
            "$APPLE_CHECK_IMAGE_ID" "$APPLE_CHECK_IMAGE_CONFIG_ID" \
            "$SHA256_CARGO_VENDOR_CLOSURE_V1"
    fi
}

# A container with the compiler, for an ordinary user and without a network. The arguments before -- are more mounts.
rust_container() {
    local -a mounts=()
    local status=0
    while [ "$1" != -- ]; do mounts+=("$1"); shift; done
    shift
    CONTAINER_ID="$("$CLIENT" --host "unix://$SOCK" create --pull=never --network=none --read-only --user 1000:1000 \
        --cap-drop=ALL --security-opt=no-new-privileges --security-opt=apparmor=docker-default --pids-limit=1024 \
        --memory=5g --memory-swap=5g --ulimit nofile=65536:65536 --ulimit core=0:0 \
        --mount "type=bind,source=$ROOT/focused-rust-test-source,target=/source,readonly" \
        --mount "type=bind,source=$ROOT/focused-rust-test-target,target=/cargo-target" \
        --mount type=bind,source=/mnt/rustdesk-sealed-inputs/cargo-vendor,target=/vendor,readonly \
        --mount type=bind,source=/mnt/rustdesk-sealed-inputs/cargo-vendor-config.toml,target=/inputs/config.toml,readonly \
        --mount "type=bind,source=$ROOT/passwd,target=/etc/passwd,readonly" \
        --mount "type=bind,source=$ROOT/machine-id,target=/etc/machine-id,readonly" "${mounts[@]}" \
        --tmpfs /tmp:rw,exec,nosuid,nodev,size=3g,mode=700,uid=1000,gid=1000 --workdir /source \
        "$DEV_CHECK_IMAGE_CONFIG_ID" /bin/bash -euo pipefail -c '
            mkdir /tmp/home /tmp/cargo-home
            sed "s#^directory = \"/online/cargo-vendor\"#directory = \"/vendor\"#" /inputs/config.toml \
                >/tmp/cargo-home/config.toml
            exec env -u RUSTUP_TOOLCHAIN HOME=/tmp/home CARGO_HOME=/tmp/cargo-home CARGO_TARGET_DIR=/cargo-target LC_ALL=C \
                PATH=/usr/local/rustup/toolchains/1.75.0-x86_64-unknown-linux-gnu/bin:/usr/bin:/bin "$@"' rust "$@")" \
        || fail 'cannot create the container for the Rust tests'
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" 2>&1 || status=$?
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    return "$status"
}

# The modes that build Rust tests. The whole guest is thrown away afterwards.
run_rust_tests() {
    local inputs=/mnt/rustdesk-sealed-inputs source=$ROOT/focused-rust-test-source target=$ROOT/focused-rust-test-target
    local status=0 name
    local image=$inputs/verifier-images/devcheck.docker.tar.gz
    local -a driver=(python3 -I -S /source/scripts/native-tests.py) groups=("${RUST_TEST_COMMAND[@]:1}") display=() pulse=()
    [ "$(sha256sum <"$RUST_TEST_SOURCE_ARCHIVE")" = "$RUST_TEST_SOURCE_ARCHIVE_SHA256  -" ] \
        || fail 'the source for the Rust tests differs'
    mkdir "$source" "$target" "$inputs"
    tar -xf "$RUST_TEST_SOURCE_ARCHIVE" --no-same-owner --no-same-permissions -C "$source"
    chown -R 1000:1000 "$source" "$target"
    mount -t virtiofs -o ro,nodev,nosuid,noexec rustdesk-sealed-inputs "$inputs"
    SEALED_INPUTS_MOUNTED=1
    [ "$(sha256sum <"$image")" = "$SHA256_DEV_CHECK_IMAGE_ARCHIVE  -" ] || fail 'the compiler image differs from its pin'
    "$CLIENT" --host "unix://$SOCK" load --input "$image" >/dev/null
    # Files of root, in which the ordinary user has an entry of its own.
    printf 'root:x:0:0:root:/root:/bin/sh\ntests:x:1000:1000:tests:/tmp/home:/bin/sh\n' >"$ROOT/passwd"
    printf '727573746465736b2d76696577657231\n' >"$ROOT/machine-id"
    chmod 0444 "$ROOT/passwd" "$ROOT/machine-id"
    case "${RUST_TEST_COMMAND[0]}" in
        pake) rust_container -- bash scripts/run-pake-timing-tests.sh "${groups[@]}" || status=$? ;;
        native)
            rust_container -- "${driver[@]}" build "${groups[@]}" || fail 'the tests do not compile'
            prepare_engine_xvfb "$inputs/xvfb-debs" "$source/scripts"
            display=(--mount "type=bind,source=$ROOT/engine-xvfb/root,target=/xvfb-root,readonly"
                --mount "type=bind,source=$ROOT/engine-xvfb/root/usr/bin/xkbcomp,target=/usr/bin/xkbcomp,readonly")
            install -o 1000 -g 1000 -m 0400 /mnt/rustdesk-verifier-inputs/pa-runtime-candidate.tar.gz "$ROOT/pa.tar.gz"
            pulse=(--mount "type=bind,source=$ROOT/pa.tar.gz,target=/inputs/pa-runtime.tar.gz,readonly")
            for name in PA_RUNTIME_CANDIDATE_ARCHIVE_SIZE PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256 \
                PA_RUNTIME_CANDIDATE_MANIFEST_SHA256 PA_RUNTIME_PULSEAUDIO_VERSION PA_RUNTIME_PULSEAUDIO_SHA256 \
                PA_RUNTIME_PULSEAUDIO_SIZE DEV_CHECK_IMAGE_ID DEV_CHECK_DEBIAN_SNAPSHOT DEV_CHECK_SECURITY_SNAPSHOT; do
                pulse+=(--env "$name=${!name}")
            done
            rust_container "${display[@]}" "${pulse[@]}" -- "${driver[@]}" run "${groups[@]}" || status=$?
            if [ -d "$target/native/xdo" ]; then
                # The product takes this library only from here, and only if it belongs to root.
                cp -r --preserve=mode -- "$target/native/xdo" "$ROOT/xdo"
                chmod 0755 "$ROOT/xdo" "$ROOT"/xdo/*
                for name in "$ROOT"/xdo/*; do
                    rust_container "${display[@]}" --mount "type=bind,source=$name,target=/usr/lib/rustdesk-fork,readonly" \
                        -- "${driver[@]}" library "${name##*/}" || status=$?
                done
            fi
            # The other accounts of these tests have to reach the programs.
            install -d -m 0755 /var/lib/native-tests
            find "$target/native" -maxdepth 1 -type f -exec install -m 0755 -t /var/lib/native-tests {} +
            NATIVE_TESTS_MADE=/var/lib/native-tests python3 -I -S "$source/scripts/native-tests.py" root "${groups[@]}" \
                || status=$?
            ;;
        ipc)
            # Functions of the service's sockets, compiled in the container and run between root and two accounts.
            rust_container --mount "type=bind,source=$inputs/cargo-vendor/libc-0.2.171,target=/ipc-libc,readonly" -- \
                bash -euc 'python3 -I -S scripts/run-linux-ipc-parent-tests.py build
                    python3 -I -S scripts/run-linux-ipc-listener-tests.py build' || fail 'the IPC tests do not compile'
            python3 -B -I -S "$source/scripts/run-linux-ipc-parent-tests.py" native \
                "$(sha256sum <"$target/ipc-parent" | cut -d ' ' -f 1)" || status=$?
            python3 -B -I -S "$source/scripts/run-linux-ipc-listener-tests.py" native \
                "$(sha256sum <"$target/ipc-listener" | cut -d ' ' -f 1)" \
                "$(sha256sum <"$target/ipc-listener-barrier.so" | cut -d ' ' -f 1)" || status=$?
            ;;
        *) fail 'unknown Rust test command' ;;
    esac
    stop_docker_authority
    umount "$inputs"
    SEALED_INPUTS_MOUNTED=0
    [ "$status" -eq 0 ] || fail 'Rust tests failed; their output is above'
}

stage_android_owner_kotlin_jar() {
    local source_home=$1 staged_home=$2 group=$3 artifact=$4 version=$5
    local size=$6 digest=$7 extension=${8:-jar} source_root relative destination
    local -a matches=()

    source_root="$source_home/caches/modules-2/files-2.1/$group/$artifact/$version"
    [ -d "$source_root" ] && [ ! -L "$source_root" ] \
        || fail "sealed Android owner-state artifact root is absent: $group:$artifact:$version"
    mapfile -t matches < <(find "$source_root" -mindepth 2 -maxdepth 2 -type f \
        -name "$artifact-$version.$extension" -print | LC_ALL=C sort)
    [ "${#matches[@]}" -eq 1 ] \
        || fail "expected one sealed Android owner-state artifact: $group:$artifact:$version"
    [ ! -L "${matches[0]}" ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' -- "${matches[0]}")" = \
             "1000:1000:400:1:$size" ] \
        && [ "$(sha256sum "${matches[0]}" | awk '{ print $1 }')" = "$digest" ] \
        || fail "sealed Android owner-state artifact differs: $group:$artifact:$version"
    relative=${matches[0]#"$source_home"/}
    [ "$relative" != "${matches[0]}" ] && [ -n "$relative" ] \
        || fail "sealed Android owner-state artifact escaped its root: $group:$artifact:$version"
    destination="$staged_home/$relative"
    install -D -o 1000 -g 1000 -m 0400 -- "${matches[0]}" "$destination"
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$destination")" = \
      "1000:1000:400:1:$size" ] \
        && [ "$(sha256sum "$destination" | awk '{ print $1 }')" = "$digest" ] \
        || fail "staged Android owner-state artifact differs: $group:$artifact:$version"
}

run_android_owner_tests() {
    local inputs=/mnt/rustdesk-sealed-inputs
    local source_root=$ROOT/android-owner-source
    local output=$ROOT/android-owner-tests.out
    local builder_archive=$inputs/build-images/android-builder.docker.tar.gz
    local gradle_home=$inputs/gradle-home
    local staged_gradle_home=$ROOT/android-owner-gradle-home
    local load_output container_status=0 inspect namespace_inspect result_line
    local source_archive_sha input_mount_options source_before

    [[ "$ANDROID_OWNER_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'focused Android owner-state source commit is malformed'
    [[ "$ANDROID_OWNER_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'focused Android owner-state source tree is malformed'
    [[ "$ANDROID_OWNER_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'focused Android owner-state source archive digest is malformed'
    [ -f "$ANDROID_OWNER_SOURCE_ARCHIVE" ] && [ ! -L "$ANDROID_OWNER_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$ANDROID_OWNER_SOURCE_ARCHIVE")" = \
             4000:4000:400:1 ] \
        || fail 'focused Android owner-state source archive metadata differs'
    source_archive_sha="$(sha256sum "$ANDROID_OWNER_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_archive_sha" = "$ANDROID_OWNER_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Android owner-state source archive digest differs'

    rm -rf -- "$source_root"
    mkdir "$source_root"
    tar -xf "$ANDROID_OWNER_SOURCE_ARCHIVE" --no-same-owner --no-same-permissions \
        -C "$source_root" \
        || fail 'cannot extract the exact Android owner-state source archive'
    chown -R 1000:1000 "$source_root"
    [ "$(sha256sum "$source_root/scripts/smoke-verifier-vm-authority-guest.sh" \
              | awk '{ print $1 }')" = \
      "$(sha256sum "${BASH_SOURCE[0]}" | awk '{ print $1 }')" ] \
        || fail 'Android owner-state source archive differs from its guest bootstrap'
    [ "$(stat -c '%u:%g:%a:%h' -- \
        "$source_root/scripts/test-android-owner-state.sh")" = 1000:1000:700:1 ] \
        || fail 'Android owner-state executable test entry metadata differs'
    source_before="$source_archive_sha:$(sha256sum \
        "$source_root/scripts/pins.env" \
        "$source_root/scripts/test-android-owner-state.sh" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/ExternalLink.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/InjectedInputGuard.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/common.kt" \
        "$source_root/flutter/android/app/src/test/kotlin/com/carriez/flutter_hbb/ExternalLinkTest.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/ControlledConnectionType.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/ControlledCaptureOwnerState.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/ControlledInputOwner.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/ExactOwnerBoundedQueue.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/MainServiceGenerationOwner.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/MainServiceStarts.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/MainServiceStatusOwner.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/RecordingCopy.kt" \
        "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/VoiceCallOwnerState.kt" \
        "$source_root/flutter/android/app/src/test/kotlin/com/carriez/flutter_hbb/AndroidOwnerStateTest.kt" \
        "$source_root/flutter/android/app/src/test/kotlin/com/carriez/flutter_hbb/VoiceCallOwnerStateTest.kt")"

    mkdir "$inputs"
    mount -t virtiofs -o ro,nodev,nosuid,noexec rustdesk-sealed-inputs "$inputs" \
        || fail 'cannot mount the sealed Android owner-state input authority'
    SEALED_INPUTS_MOUNTED=1
    input_mount_options="$(findmnt -n -o OPTIONS --target "$inputs")" \
        || fail 'sealed Android owner-state input mount is absent'
    case ",$input_mount_options," in *,ro,*) ;; *) fail 'sealed Android owner-state inputs are writable' ;; esac
    case ",$input_mount_options," in *,nodev,*) ;; *) fail 'sealed Android owner-state inputs permit devices' ;; esac
    case ",$input_mount_options," in *,nosuid,*) ;; *) fail 'sealed Android owner-state inputs permit set-user-ID execution' ;; esac
    case ",$input_mount_options," in *,noexec,*) ;; *) fail 'sealed Android owner-state inputs permit direct execution' ;; esac

    [ -d "$gradle_home" ] && [ ! -L "$gradle_home" ] \
        && [ "$(stat -c '%u:%g:%a' -- "$gradle_home")" = 1000:1000:500 ] \
        || fail 'sealed Android owner-state Gradle seed metadata differs'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$builder_archive")" = \
      "1000:1000:400:1:$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE" ] \
        && [ "$(sha256sum "$builder_archive" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE" ] \
        || fail 'sealed Android-builder image archive differs'

    [ ! -e "$staged_gradle_home" ] && [ ! -L "$staged_gradle_home" ] \
        || fail 'private Android owner-state compiler staging root is occupied'
    mkdir "$staged_gradle_home"
    stage_android_owner_kotlin_jar "$gradle_home" "$staged_gradle_home" \
        org.jetbrains.kotlin kotlin-compiler-embeddable "$ANDROID_KOTLIN_VERSION" \
        "$SIZE_ANDROID_KOTLIN_COMPILER_EMBEDDABLE" "$SHA256_ANDROID_KOTLIN_COMPILER_EMBEDDABLE"
    stage_android_owner_kotlin_jar "$gradle_home" "$staged_gradle_home" \
        org.jetbrains.kotlin kotlin-stdlib "$ANDROID_KOTLIN_STDLIB_VERSION" \
        "$SIZE_ANDROID_KOTLIN_STDLIB" "$SHA256_ANDROID_KOTLIN_STDLIB"
    stage_android_owner_kotlin_jar "$gradle_home" "$staged_gradle_home" \
        org.jetbrains.kotlin kotlin-script-runtime "$ANDROID_KOTLIN_VERSION" \
        "$SIZE_ANDROID_KOTLIN_SCRIPT_RUNTIME" "$SHA256_ANDROID_KOTLIN_SCRIPT_RUNTIME"
    stage_android_owner_kotlin_jar "$gradle_home" "$staged_gradle_home" \
        org.jetbrains.kotlin kotlin-reflect "$ANDROID_KOTLIN_COMPILER_REFLECT_VERSION" \
        "$SIZE_ANDROID_KOTLIN_REFLECT" "$SHA256_ANDROID_KOTLIN_REFLECT"
    stage_android_owner_kotlin_jar "$gradle_home" "$staged_gradle_home" \
        org.jetbrains.kotlin kotlin-daemon-embeddable "$ANDROID_KOTLIN_VERSION" \
        "$SIZE_ANDROID_KOTLIN_DAEMON_EMBEDDABLE" "$SHA256_ANDROID_KOTLIN_DAEMON_EMBEDDABLE"
    stage_android_owner_kotlin_jar "$gradle_home" "$staged_gradle_home" \
        org.jetbrains.kotlinx kotlinx-coroutines-core-jvm "$ANDROID_KOTLIN_COMPILER_COROUTINES_VERSION" \
        "$SIZE_ANDROID_KOTLIN_COMPILER_COROUTINES" "$SHA256_ANDROID_KOTLIN_COMPILER_COROUTINES"
    stage_android_owner_kotlin_jar "$gradle_home" "$staged_gradle_home" \
        org.jetbrains annotations "$ANDROID_KOTLIN_COMPILER_ANNOTATIONS_VERSION" \
        "$SIZE_ANDROID_KOTLIN_COMPILER_ANNOTATIONS" "$SHA256_ANDROID_KOTLIN_COMPILER_ANNOTATIONS"
    find "$staged_gradle_home" -type d -exec chmod 0555 {} +
    [ -z "$(find "$staged_gradle_home" -xdev \
        \( \( ! -type d -a ! -type f \) \
           -o \( -type d -a \( ! -uid 0 -o ! -gid 0 -o ! -perm 0555 \) \) \
           -o \( -type f -a \( ! -uid 1000 -o ! -gid 1000 -o ! -perm 0400 -o -links +1 \) \) \) \
        -print -quit)" ] \
        || fail 'private Android owner-state compiler staging closure is ambiguous'

    load_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$VERIFY_REPO/scripts/offline-image-provenance.py" verify-load \
                --archive "$builder_archive" \
                --archive-sha "$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE" \
                --archive-size "$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE" \
                --role android-builder \
                --expected-id "$ANDROID_BUILDER_IMAGE_ID" \
                --base "ubuntu:24.04@${SHA256_BASEIMAGE_UBUNTU_2404}" \
                --dockerfile-sha "$SHA256_ANDROID_BUILDER_CERTIFICATION_DOCKERFILE" \
                --recipe-sha "$SHA256_ANDROID_BUILDER_DOCKERFILE" \
                --dpkg-sha "$SHA256_ANDROID_BUILDER_DPKG_MANIFEST" \
                --bootstrap-image-id "$ANDROID_BUILDER_BOOTSTRAP_IMAGE_ID" \
                --bootstrap-manifest-id "$ANDROID_BUILDER_BOOTSTRAP_MANIFEST_ID" \
                --source-date-epoch "$SOURCE_DATE_EPOCH_PIN" \
                --config-id "$ANDROID_BUILDER_CONFIG_ID" \
                --manifest-id "$ANDROID_BUILDER_MANIFEST_ID"
    )" || fail 'certified Android-builder image verification/load failed'
    [ "$load_output" = "loaded and verified android-builder $ANDROID_BUILDER_IMAGE_ID" ] \
        || fail "Android-builder image receipt differs: $load_output"

    CONTAINER_ID="$(
        "$CLIENT" --host "unix://$SOCK" create \
            --name rustdesk-android-owner-tests \
            --pull=never \
            --network=none \
            --read-only \
            --pids-limit=128 \
            --memory=1g \
            --memory-swap=1g \
            --cpus=2 \
            --ulimit nofile=512:512 \
            --ulimit core=0:0 \
            --cap-drop=ALL \
            --security-opt=no-new-privileges \
            --security-opt=apparmor=docker-default \
            --user 1000:1000 \
            --mount "type=bind,source=$source_root,target=/source,readonly" \
            --mount "type=bind,source=$staged_gradle_home,target=/online/gradle-home,readonly" \
            --tmpfs /tmp:rw,exec,nosuid,nodev,size=1g,mode=700,uid=1000,gid=1000 \
            --workdir /source \
            "$ANDROID_BUILDER_CONFIG_ID" \
            /bin/bash --noprofile --norc \
                /source/scripts/test-android-owner-state.sh \
                /online/gradle-home /tmp/android-owner-state-test
    )"
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'focused Android owner-state container ID is malformed'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.Config.User}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}' \
        "$CONTAINER_ID")"
    [ "$inspect" = \
      'none|true|1000:1000|1073741824|1073741824|2000000000|128|["ALL"]|["no-new-privileges","apparmor=docker-default"]' ] \
        || fail "focused Android owner-state container authority differs: $inspect"
    namespace_inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.UTSMode}}|{{.HostConfig.CgroupnsMode}}|{{json .HostConfig.Devices}}|{{json .HostConfig.PortBindings}}' \
        "$CONTAINER_ID")"
    [ "$namespace_inspect" = 'false||private||private|[]|{}' ] \
        || fail "focused Android owner-state container namespace/device/port authority differs: $namespace_inspect"
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" \
        >"$output" 2>&1 || container_status=$?
    [ "$container_status" -eq 0 ] \
        || { tail -n 160 "$output" >&2; fail "focused Android owner-state tests exited with status $container_status"; }
    [ "$(stat -c '%s' -- "$output")" -le 65536 ] \
        || fail 'focused Android owner-state output exceeds its bound'
    result_line="$(grep -Fx \
        'ANDROID_OWNER_STATE_SUITE=pass classes=11 scenarios=19 assertions=411 kotlin=2.2.21' \
        "$output")" \
        || { tail -n 160 "$output" >&2; fail 'focused Android owner-state success receipt is absent'; }
    [ "$(grep -Fc 'ANDROID_OWNER_STATE_SUITE=' "$output")" -eq 1 ] \
        || fail 'focused Android owner-state success receipt is duplicated'
    grep -Fx 'ANDROID_EXTERNAL_LINK_TEST=pass accepted=4 refused=11' "$output" \
        || fail 'Android link filter result is absent'
    [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || fail 'focused Android owner-state container did not exit cleanly'
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    "$CLIENT" --host "unix://$SOCK" image rm "$ANDROID_BUILDER_CONFIG_ID" >/dev/null
    [ "$source_before" = \
      "$source_archive_sha:$(sha256sum \
          "$source_root/scripts/pins.env" \
          "$source_root/scripts/test-android-owner-state.sh" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/ExternalLink.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/InjectedInputGuard.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/common.kt" \
          "$source_root/flutter/android/app/src/test/kotlin/com/carriez/flutter_hbb/ExternalLinkTest.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/ControlledConnectionType.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/ControlledCaptureOwnerState.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/ControlledInputOwner.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/ExactOwnerBoundedQueue.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/MainServiceGenerationOwner.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/MainServiceStarts.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/MainServiceStatusOwner.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/RecordingCopy.kt" \
          "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/VoiceCallOwnerState.kt" \
          "$source_root/flutter/android/app/src/test/kotlin/com/carriez/flutter_hbb/AndroidOwnerStateTest.kt" \
          "$source_root/flutter/android/app/src/test/kotlin/com/carriez/flutter_hbb/VoiceCallOwnerStateTest.kt")" ] \
        || fail 'focused Android owner-state source inputs changed during execution'
    [ "$(sha256sum "$ANDROID_OWNER_SOURCE_ARCHIVE" | awk '{ print $1 }')" = \
      "$source_archive_sha" ] \
        || fail 'focused Android owner-state source archive changed during execution'
    stop_docker_authority
    umount "$inputs" || fail 'cannot retire the sealed Android owner-state input mount'
    SEALED_INPUTS_MOUNTED=0
    printf '%s\n' "$result_line"
    printf 'ANDROID_OWNER_STATE_VM=pass commit=%s tree=%s classes=11 scenarios=19 assertions=411 kotlin=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none compiler_inputs=verified-copy-readonly root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined\n' \
        "$ANDROID_OWNER_SOURCE_COMMIT" "$ANDROID_OWNER_SOURCE_TREE" \
        "$ANDROID_KOTLIN_VERSION" "$ANDROID_BUILDER_IMAGE_ID" \
        "$ANDROID_BUILDER_CONFIG_ID"
}

run_cm_file_replay() {
    local inputs=/mnt/rustdesk-sealed-inputs
    local source_root=$ROOT/cm-file-replay-source
    local target=$ROOT/cm-file-replay-target
    local flat=$ROOT/cm-file-replay-flat
    local work=$ROOT/cm-file-replay-work
    local machine_id=$work/server.machine-id
    local machine_id_value=727573746465736b2d73657276657231
    local passwd=$work/peer.passwd passwd_identity passwd_sha
    local build_output=$ROOT/cm-file-build.out
    local output=$ROOT/cm-file-replay.out
    local replay_stage=cm-file-replay
    if [ "$CM_DIRECTORY_DOWNLOAD" -eq 1 ]; then
        replay_stage=directory-download
    fi
    local pa_output=$ROOT/cm-pa-product-pair.out
    local pa_candidate=/mnt/rustdesk-verifier-inputs/pa-runtime-candidate.tar.gz
    local pa_copy=$ROOT/cm-pa-runtime.tar.gz
    local input_provider=$ROOT/cm-input-provider input_provider_sha input_provider_bytes
    local xvfb_inputs=$ROOT/cm-xvfb-inputs
    local image=$inputs/verifier-images/devcheck.docker.tar.gz
    local source_sha load_output inspect machine_mount status=0 manifest_sha
    local -a git_builder=(
        setpriv --reuid=1000 --regid=1000 --clear-groups
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C
        GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
        GIT_TERMINAL_PROMPT=0 GIT_NO_REPLACE_OBJECTS=1
    )
    [[ "$ANDROID_EMULATOR_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        && [[ "$ANDROID_EMULATOR_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        && [[ "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'CM file replay identities are malformed'
    [ -f "$ANDROID_EMULATOR_SOURCE_ARCHIVE" ] && [ ! -L "$ANDROID_EMULATOR_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$ANDROID_EMULATOR_SOURCE_ARCHIVE")" = 4000:4000:400:1 ] \
        || fail 'CM file replay harness source archive authority differs'
    source_sha="$(sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_sha" = "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'CM file replay harness archive digest differs'
    [ ! -e "$source_root" ] && [ ! -L "$source_root" ] \
        || fail 'CM file replay source workspace already exists'
    mkdir -m 0700 "$source_root"
    tar -xf "$ANDROID_EMULATOR_SOURCE_ARCHIVE" --no-same-owner --no-same-permissions -C "$source_root" \
        || fail 'cannot extract exact CM file replay harness source'
    [ -z "$(find "$source_root" -xdev \( ! -type d -a ! -type f \) -print -quit)" ] \
        || fail 'CM file replay harness archive contains a non-file entry'
    chown -R 1000:1000 "$source_root"
    "${git_builder[@]}" /usr/bin/git -c init.defaultBranch=master -C "$source_root" init -q
    "${git_builder[@]}" /usr/bin/git -C "$source_root" add -f -- .
    [ "$("${git_builder[@]}" /usr/bin/git -C "$source_root" write-tree)" = \
      "$ANDROID_EMULATOR_SOURCE_TREE" ] \
        || fail 'CM file replay harness archive tree differs from the admitted commit'
    rm -rf -- "$source_root/.git"
    [ -f "$source_root/scripts/smoke-server-stage.sh" ] \
        && [ -f "$source_root/scripts/smoke-ready.sh" ] \
        && [ -f "$source_root/scripts/smoke-process-guard.py" ] \
        && [ -f "$source_root/scripts/smoke-pa-process-pair-probe.py" ] \
        || fail 'CM file replay harness programs are absent'

    mkdir "$inputs"
    mount -t virtiofs -o ro,nodev,nosuid rustdesk-sealed-inputs "$inputs" \
        || fail 'cannot mount sealed CM file replay inputs'
    SEALED_INPUTS_MOUNTED=1
    local options
    options="$(findmnt -n -o OPTIONS --target "$inputs")"
    for option in ro nodev nosuid; do
        case ",$options," in *,$option,*) ;; *) fail "CM file input lacks $option" ;; esac
    done
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$image")" = \
      "1000:1000:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        && [ "$(sha256sum "$image" | awk '{ print $1 }')" = "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'CM file replay devcheck image differs'
    load_output="$(setpriv --reuid=1000 --regid=1000 --clear-groups \
        env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
        DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
        python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
            --archive "$image" --archive-sha "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
            --archive-size "$SIZE_DEV_CHECK_IMAGE_ARCHIVE" --role devcheck \
            --expected-id "$DEV_CHECK_IMAGE_ID" --base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}" \
            --dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE" --dpkg-sha "$SHA256_DEV_CHECK_DPKG_MANIFEST" \
            --cargo-sha "$SHA256_DEV_CHECK_CARGO" --rustc-sha "$SHA256_DEV_CHECK_RUSTC" \
            --debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT" --security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT" \
            --source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH" --config-id "$DEV_CHECK_IMAGE_CONFIG_ID" \
            --manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID")" \
        || fail 'CM file replay devcheck image verification/load failed'
    [ "$load_output" = "loaded and verified devcheck $DEV_CHECK_IMAGE_ID" ] \
        || fail 'CM file replay devcheck load receipt differs'
    if [ "$CM_DIRECTORY_DOWNLOAD" -eq 0 ]; then
    [ -f "$pa_candidate" ] && [ ! -L "$pa_candidate" ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' -- "$pa_candidate")" = \
             "4000:4000:400:1:$PA_RUNTIME_CANDIDATE_ARCHIVE_SIZE" ] \
        && [ "$(sha256sum "$pa_candidate" | awk '{ print $1 }')" = \
             "$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256" ] \
        || fail 'CM product-pair PulseAudio candidate differs'
    install -o 1000 -g 1000 -m 0400 -- "$pa_candidate" "$pa_copy"
    install -d -o 1000 -g 1000 -m 0700 "$xvfb_inputs"
    local package count=0 name size digest url extra
    while IFS=$'\t' read -r name size digest url extra; do
        [ -n "$name" ] || continue
        [[ "$name" == \#* ]] && continue
        [ -z "$extra" ] && [[ "$name" =~ ^[a-z0-9][a-z0-9-]*$ ]] \
            || fail 'CM product-pair Xvfb manifest differs'
        package=/mnt/rustdesk-verifier-inputs/xvfb-debs/$name.deb
        [ -f "$package" ] && [ ! -L "$package" ] \
            && [ "$(stat -c '%u:%g:%a:%h:%s' -- "$package")" = "4000:4000:400:1:$size" ] \
            && [ "$(sha256sum "$package" | awk '{ print $1 }')" = "$digest" ] \
            || fail "CM product-pair Xvfb package differs: $name"
        install -o 1000 -g 1000 -m 0400 -- "$package" "$xvfb_inputs/$name.deb"
        count=$((count + 1))
    done <"$source_root/scripts/smoke-xvfb-packages.tsv"
    [ "$count" -eq 7 ] || fail 'CM product-pair Xvfb package count differs'
    prepare_engine_xvfb "$xvfb_inputs" "$source_root/scripts"
    fi

    install -d -o 1000 -g 1000 -m 0700 "$work" "$target"
    printf 'CM_FILE_BUILD_STAGE=begin commit=%s tree=%s builder=%s\n' \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$ANDROID_EMULATOR_SOURCE_TREE" "$DEV_CHECK_IMAGE_CONFIG_ID"
    CONTAINER_ID="$("$CLIENT" --host "unix://$SOCK" create \
        --name rustdesk-cm-file-build --pull=never --network=none --read-only \
        --user 1000:1000 --pids-limit=1024 --memory=12g --memory-swap=12g --cpus=4 \
        --ulimit nofile=8192:8192 --ulimit core=0:0 \
        --cap-drop=ALL --security-opt=no-new-privileges --security-opt=apparmor=docker-default \
        --tmpfs /tmp:rw,exec,nosuid,nodev,mode=1777,size=2g \
        --env HOME=/tmp/android-peer-build --env CARGO_HOME=/tmp/smoke-cargo-home \
        --env CARGO_TARGET_DIR=/smoke-target --env CARGO_INCREMENTAL=0 \
        --env CARGO_NET_OFFLINE=true --env CARGO_NET_RETRY=0 \
        --env "RUSTUP_TOOLCHAIN=${RUST_VERSION}.0-x86_64-unknown-linux-gnu" \
        --env "SMOKE_EXPECTED_RUSTUP_TOOLCHAIN=${RUST_VERSION}.0-x86_64-unknown-linux-gnu" \
        --env "SMOKE_EXPECTED_VENDOR_CLOSURE_SHA256=$SHA256_CARGO_VENDOR_CLOSURE_V1" \
        --env "SMOKE_EXPECTED_VENDOR_CONFIG_SHA256=$SHA256_CARGO_VENDOR_CONFIG" \
        --env "CM_DIRECTORY_DOWNLOAD=$CM_DIRECTORY_DOWNLOAD" \
        --env CARGO_BUILD_JOBS=4 --env CARGO_PROFILE_DEV_DEBUG=0 --env CARGO_PROFILE_TEST_DEBUG=0 \
        --mount "type=bind,source=$source_root,target=/work,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$inputs,target=/online,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$target,target=/smoke-target,bind-recursive=disabled" \
        --workdir /work "$DEV_CHECK_IMAGE_CONFIG_ID" \
        /bin/bash --noprofile --norc /work/scripts/smoke-server-stage.sh cm-file-build)"
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'CM file build container identity is malformed'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.Config.User}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}|{{json .HostConfig.PortBindings}}|{{json .HostConfig.Devices}}' "$CONTAINER_ID")"
    [ "$inspect" = 'none|true|1000:1000|12884901888|12884901888|4000000000|1024|["ALL"]|["no-new-privileges","apparmor=docker-default"]|{}|[]' ] \
        || fail 'CM file build container confinement differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.UTSMode}}|{{.HostConfig.CgroupnsMode}}' "$CONTAINER_ID")"
    [ "$inspect" = 'false||private||private' ] \
        || fail 'CM file build container namespace authority differs'
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" 2>&1 \
        | tee "$build_output" || status=$?
    [ "$status" -eq 0 ] && [ "$(stat -c '%s' -- "$build_output")" -le 4194304 ] \
        || { tail -n 160 "$build_output" >&2; fail "CM file build failed: $status"; }
    [ "$(grep -Fxc 'CM_FILE_BUILD=pass server=production viewer=production-session files=11 network=none' "$build_output")" -eq 1 ] \
        || fail 'CM file build product receipt differs'
    [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || fail 'CM file build container did not exit cleanly'
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        || fail 'CM file build left a container'
    [ "$(stat -c '%u:%g:%a:%h' -- "$target/android-peer-manifest.sha256")" = 1000:1000:444:1 ] \
        || fail 'CM file build manifest metadata differs'
    install -d -o 1000 -g 1000 -m 0700 "$flat" "$flat/debug" "$flat/debug/examples"
    local relative mode
    while read -r relative mode; do
        [ -f "$target/$relative" ] && [ ! -L "$target/$relative" ] \
            && [ "$(stat -c '%u:%g:%a' -- "$target/$relative")" = "1000:1000:$mode" ] \
            || fail "CM file build artifact authority differs: $relative"
        install -o 1000 -g 1000 -m 0555 -- "$target/$relative" "$flat/$relative"
        [ "$(stat -c '%u:%g:%a:%h' -- "$flat/$relative")" = 1000:1000:555:1 ] \
            && cmp -s -- "$target/$relative" "$flat/$relative" \
            || fail "CM file replay copy differs: $relative"
    done <<'LAYOUT'
debug/rustdesk 755
debug/examples/seed_password 755
debug/examples/probe_client 755
debug/examples/smoke_readiness 755
debug/examples/video_pipeline_probe 755
flutter-peer-source-x11 555
smoke-x11-motion 555
smoke-bind-loopback.so 555
smoke-server-launcher 555
production-viewer-file-tests 555
LAYOUT
    [ "$(wc -l < "$target/android-peer-manifest.sha256")" -eq 11 ] \
        || fail 'CM file build manifest entry count differs'
    (cd "$target" && sha256sum --check --status android-peer-manifest.sha256) \
        || fail 'CM file build artifact digests differ'
    manifest_sha="$(sha256sum "$target/android-peer-manifest.sha256" | awk '{ print $1 }')"
    sed 's/^/CM_FILE_BUILD_ARTIFACT /' "$target/android-peer-manifest.sha256"
    printf 'CM_FILE_PEER_BUILD=pass commit=%s tree=%s builder=%s files=11 network=none\n' \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$ANDROID_EMULATOR_SOURCE_TREE" "$DEV_CHECK_IMAGE_CONFIG_ID"
    printf '%s\n' "$machine_id_value" >"$machine_id"
    chown 1000:1000 "$machine_id"
    chmod 0400 "$machine_id"
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$machine_id")" = 1000:1000:400:1:33 ] \
        && [ "$(<"$machine_id")" = "$machine_id_value" ] \
        || fail 'CM file replay private machine identity differs'
    printf '%s\n%s\n' 'root:x:0:0:root:/root:/usr/sbin/nologin' \
        'rustdesk-evidence:x:1000:1000:RustDesk file evidence:/tmp/rd-cm-file-replay:/usr/sbin/nologin' >"$passwd"
    chown 1000:1000 "$passwd"
    chmod 0400 "$passwd"
    [ -f "$passwd" ] && [ ! -L "$passwd" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$passwd")" = 1000:1000:400:1 ] \
        || fail 'CM file peer passwd identity differs'
    passwd_identity="$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$passwd")"
    passwd_sha="$(sha256sum "$passwd" | awk '{ print $1 }')"
    CONTAINER_ID="$("$CLIENT" --host "unix://$SOCK" create \
        --name rustdesk-cm-file-replay --pull=never --network=none --read-only \
        --user 1000:1000 --pids-limit=256 --memory=2g --memory-swap=2g --cpus=2 \
        --ulimit nofile=4096:4096 --ulimit core=0:0 \
        --cap-drop=ALL --security-opt=no-new-privileges --security-opt=apparmor=docker-default \
        --tmpfs /tmp:rw,exec,nosuid,nodev,mode=1777,size=256m \
        --mount "type=bind,source=$source_root,target=/work,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$flat,target=/smoke-target,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$passwd,target=/etc/passwd,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$machine_id,target=/etc/machine-id,readonly,bind-recursive=disabled" \
        --workdir /work "$DEV_CHECK_IMAGE_CONFIG_ID" \
        /bin/bash --noprofile --norc /work/scripts/smoke-server-stage.sh "$replay_stage")"
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'CM file replay container identity is malformed'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.Config.User}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}|{{json .HostConfig.PortBindings}}|{{json .HostConfig.Devices}}' "$CONTAINER_ID")"
    [ "$inspect" = 'none|true|1000:1000|2147483648|2147483648|2000000000|256|["ALL"]|["no-new-privileges","apparmor=docker-default"]|{}|[]' ] \
        || fail 'CM file replay container confinement differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.UTSMode}}|{{.HostConfig.CgroupnsMode}}' "$CONTAINER_ID")"
    [ "$inspect" = 'false||private||private' ] \
        || fail 'CM file replay container namespace authority differs'
    machine_mount="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{range .Mounts}}{{printf "%s\t%s\t%s\t%t\n" .Type .Source .Destination .RW}}{{end}}' \
        "$CONTAINER_ID" | awk -F '\t' '$3 == "/etc/machine-id" { print }')"
    [ "$machine_mount" = "bind	$machine_id	/etc/machine-id	false" ] \
        || fail 'CM file replay private machine identity mount differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{range .Mounts}}{{if eq .Destination "/etc/passwd"}}{{printf "%s|%s|%t" .Type .Source .RW}}{{end}}{{end}}' "$CONTAINER_ID")"
    [ "$inspect" = "bind|$passwd|false" ] \
        || fail 'CM file replay private passwd mount differs'
    printf 'CM_FILE_REPLAY_STAGE=begin commit=%s manifest_sha256=%s\n' \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$manifest_sha"
    set +e
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" 2>&1 | tee "$output"
    status=$?
    set -e
    [ "$status" -eq 0 ] && [ "$(stat -c '%s' -- "$output")" -le 4194304 ] \
        || { tail -n 160 "$output" >&2; fail "CM file replay failed: $status"; }
    if [ "$CM_DIRECTORY_DOWNLOAD" -eq 1 ]; then
        [ "$(grep -Fxc 'DIRECTORY_DOWNLOAD_REPLAY=pass auth=cpace viewer=production-session files=4 network=container-loopback cleanup=server-joined' "$output")" -eq 1 ] \
            || fail 'directory download receipt is absent or duplicated'
    else
    [ "$(grep -Fxc 'CM_FILE_REPLAY=pass auth=cpace cm=post-login-dir prelogin-create=refused postlogin-create=committed premature-write=refused-cleaned short-write=refused-cleaned committed-write=exact-bytes multi-file-write=two-files-four-blocks-exact-bytes peer-error=reported-cleaned cancel=directory-barrier-cleaned owner-loss=staged-then-cleaned reconnect=new-owner-exact-bytes live-owner=both-commit-whole-files same-peer-overlap=successor-serves-after-predecessor-retire cleanup-failure=reported digest-cleanup-failure=reported direct-read-open-error=terminal-once direct-read-after-error=digest-confirmed-150001-bytes-done-once viewer-download=production-session-exact-bytes viewer-digest-directory=refused-preserved viewer-after-refusal=same-connection-exact-bytes network=container-loopback cleanup=server-joined' "$output")" -eq 1 ] \
        || fail 'CM file replay product receipt is absent or duplicated'
    [ "$(grep -Fxc 'PA_PRODUCTION_CM_REFUSAL=pass principal=same-uid-unrelated-process action=silent-connect result=eof-before-750ms endpoint=cm-owned-pa server=production network=container-loopback' "$output")" -eq 1 ] \
        || fail 'production CM _pa wrong-peer refusal receipt is absent or duplicated'
    fi
    [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || fail 'CM file replay container did not exit cleanly'
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        || fail 'CM file replay left a container'
    [ "$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$passwd")" = "$passwd_identity" ] \
        && [ "$(sha256sum "$passwd" | awk '{ print $1 }')" = "$passwd_sha" ] \
        || fail 'CM file peer passwd changed during execution'
    if [ "$CM_DIRECTORY_DOWNLOAD" -eq 0 ]; then
    [ -f "$target/libxdo.so.3" ] && [ ! -L "$target/libxdo.so.3" ] \
        && [ "$(stat -c '%u:%g:%a:%h' "$target/libxdo.so.3")" = 1000:1000:644:1 ] \
        || fail 'CM input-provider build metadata differs'
    input_provider_bytes="$(stat -c '%s' "$target/libxdo.so.3")"
    [ "$input_provider_bytes" -gt 0 ] && [ "$input_provider_bytes" -le 1048576 ] \
        || fail 'CM input-provider build exceeds its size bound'
    input_provider_sha="$(sha256sum <"$target/libxdo.so.3" | awk '{print $1}')"
    [ "$(grep -Fxc "NATIVE_XDO_BUILD=pass sha256=$input_provider_sha bytes=$input_provider_bytes version=3.20160805.1-rustdesk24 source=checked-in" "$build_output")" -eq 1 ] \
        || fail 'CM input-provider build receipt differs'
    [ ! -e "$input_provider" ] && [ ! -L "$input_provider" ] \
        || fail 'CM input-provider installation is already occupied'
    install -d -o 0 -g 0 -m 0555 "$input_provider"
    install -o 0 -g 0 -m 0444 "$target/libxdo.so.3" "$input_provider/libxdo.so.3"
    [ "$(stat -c '%u:%g:%a:%h:%s' "$input_provider/libxdo.so.3")" = "0:0:444:1:$input_provider_bytes" ] \
        && cmp -s "$target/libxdo.so.3" "$input_provider/libxdo.so.3" \
        || fail 'CM protected input-provider copy differs'
    CONTAINER_ID="$("$CLIENT" --host "unix://$SOCK" create \
        --name rustdesk-cm-pa-product-pair --pull=never --network=none --read-only \
        --user 1000:1000 --pids-limit=1024 --memory=4g --memory-swap=4g --cpus=2 \
        --ulimit nofile=4096:4096 --ulimit core=0:0 \
        --cap-drop=ALL --security-opt=no-new-privileges --security-opt=apparmor=docker-default \
        --tmpfs /tmp:rw,exec,nosuid,nodev,mode=1777,size=1g \
        --tmpfs /tmp/.X11-unix:rw,nosuid,nodev,noexec,mode=1777,size=1m \
        --env HOME=/tmp/home \
        --env "CM_INPUT_PROVIDER_SHA256=$input_provider_sha" \
        --env "PA_RUNTIME_CANDIDATE_ARCHIVE_SIZE=$PA_RUNTIME_CANDIDATE_ARCHIVE_SIZE" \
        --env "PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256=$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256" \
        --env "PA_RUNTIME_CANDIDATE_MANIFEST_SHA256=$PA_RUNTIME_CANDIDATE_MANIFEST_SHA256" \
        --env "DEV_CHECK_IMAGE_ID=$DEV_CHECK_IMAGE_ID" \
        --env "DEV_CHECK_DEBIAN_SNAPSHOT=$DEV_CHECK_DEBIAN_SNAPSHOT" \
        --env "DEV_CHECK_SECURITY_SNAPSHOT=$DEV_CHECK_SECURITY_SNAPSHOT" \
        --env "PA_RUNTIME_PULSEAUDIO_VERSION=$PA_RUNTIME_PULSEAUDIO_VERSION" \
        --env "PA_RUNTIME_PULSEAUDIO_SHA256=$PA_RUNTIME_PULSEAUDIO_SHA256" \
        --env "PA_RUNTIME_PULSEAUDIO_SIZE=$PA_RUNTIME_PULSEAUDIO_SIZE" \
        --mount "type=bind,source=$source_root,target=/source,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$source_root,target=/work,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$flat,target=/smoke-target,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$input_provider,target=/usr/lib/rustdesk-fork,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$ROOT/engine-xvfb/root,target=/xvfb-root,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$ROOT/engine-xvfb/root/usr/bin/xkbcomp,target=/usr/bin/xkbcomp,readonly" \
        --mount "type=bind,source=$pa_copy,target=/inputs/pa-runtime.tar.gz,readonly" \
        --mount "type=bind,source=$machine_id,target=/etc/machine-id,readonly,bind-recursive=disabled" \
        --workdir /source "$DEV_CHECK_IMAGE_CONFIG_ID" \
        /bin/bash --noprofile --norc /source/scripts/run-pa-runtime-tests.sh \
        /inputs/pa-runtime.tar.gz --product-pair)"
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'CM PulseAudio product-pair container identity differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.Config.User}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}|{{json .HostConfig.PortBindings}}|{{json .HostConfig.Devices}}' "$CONTAINER_ID")"
    [ "$inspect" = 'none|true|1000:1000|4294967296|4294967296|2000000000|1024|["ALL"]|["no-new-privileges","apparmor=docker-default"]|{}|[]' ] \
        || fail 'CM PulseAudio product-pair confinement differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{range $i, $m := .Mounts}}{{if $i}}{{println}}{{end}}{{$m.Type}}|{{$m.Source}}|{{$m.Destination}}|{{$m.RW}}{{end}}' \
        "$CONTAINER_ID" | LC_ALL=C sort)"
    local expected_mounts
    expected_mounts="$(printf '%s\n' \
        "bind|$source_root|/source|false" \
        "bind|$source_root|/work|false" \
        "bind|$flat|/smoke-target|false" \
        "bind|$input_provider|/usr/lib/rustdesk-fork|false" \
        "bind|$ROOT/engine-xvfb/root|/xvfb-root|false" \
        "bind|$ROOT/engine-xvfb/root/usr/bin/xkbcomp|/usr/bin/xkbcomp|false" \
        "bind|$pa_copy|/inputs/pa-runtime.tar.gz|false" \
        "bind|$machine_id|/etc/machine-id|false" | LC_ALL=C sort)"
    if [ "$inspect" != "$expected_mounts" ]; then
        printf 'CM PulseAudio product-pair actual mounts:\n%s\nexpected mounts:\n%s\n' \
            "$inspect" "$expected_mounts" >&2
        fail 'CM PulseAudio product-pair mount authority differs'
    fi
    printf 'CM_PA_PRODUCT_PAIR_STAGE=begin commit=%s manifest_sha256=%s\n' \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$manifest_sha"
    set +e
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" 2>&1 | tee "$pa_output"
    status=$?
    set -e
    [ "$status" -eq 0 ] && [ "$(stat -c '%s' -- "$pa_output")" -le 4194304 ] \
        || { tail -n 160 "$pa_output" >&2; fail "CM PulseAudio product-pair failed: $status"; }
    [ "$(grep -Fxc "PA_RUNTIME_ARCHIVE=pass packages=40 base=$DEV_CHECK_IMAGE_ID sha256=$PA_RUNTIME_CANDIDATE_ARCHIVE_SHA256" "$pa_output")" -eq 1 ] \
        && [ "$(grep -Fxc 'PA_RUNTIME_MONITOR=pass source=rd_pa_test.monitor signal=sine440 probe=pacat-native' "$pa_output")" -eq 1 ] \
        && [ "$(grep -Ec '^VIDEO_PIPELINE_AUDIO_OK frames=[1-9][0-9]* peak_milli=[1-9][0-9]*$' "$pa_output")" -eq 1 ] \
        || fail 'CM PulseAudio product-pair input or decoded-signal receipt differs'
    [ "$(grep -Fxc 'PA_PRODUCTION_PAIR=pass auth=cpace cm=exact-child source=private-monitor signal=nonzero-opus viewer=remote video=decoded network=container-loopback cleanup=server-motion-xvfb-joined' "$pa_output")" -eq 1 ] \
        && [ "$(grep -Fxc 'PA_RUNTIME_PRODUCT_PAIR=pass daemon=16.1 source=rd_pa_test.monitor signal=sine440 network=none uid=1000 cleanup=joined' "$pa_output")" -eq 1 ] \
        || fail 'CM PulseAudio product-pair native receipts are absent or duplicated'
    [ "$(grep -Fxc "CM_INPUT_PROVIDER=pass sha256=$input_provider_sha path=fixed loaded=production-server login=remote unchanged=true" "$pa_output")" -eq 1 ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' "$input_provider/libxdo.so.3")" = "0:0:444:1:$input_provider_bytes" ] \
        && cmp -s "$target/libxdo.so.3" "$input_provider/libxdo.so.3" \
        || fail 'CM production input-provider observation or retained bytes differ'
    [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || fail 'CM PulseAudio product-pair container did not exit cleanly'
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        || fail 'CM PulseAudio product-pair left a container'
    fi
    [ "$(sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | awk '{ print $1 }')" = "$source_sha" ] \
        && [ "$(sha256sum "$target/android-peer-manifest.sha256" | awk '{ print $1 }')" = "$manifest_sha" ] \
        && (cd "$target" && sha256sum --check --status android-peer-manifest.sha256) \
        || fail 'CM file replay source or build changed during execution'
    while read -r relative mode; do
        [ "$(stat -c '%u:%g:%a:%h' -- "$flat/$relative")" = 1000:1000:555:1 ] \
            && cmp -s -- "$target/$relative" "$flat/$relative" \
            || fail "CM file replay copy changed: $relative"
    done <<'LAYOUT'
debug/rustdesk 755
debug/examples/seed_password 755
debug/examples/probe_client 755
debug/examples/smoke_readiness 755
debug/examples/video_pipeline_probe 755
flutter-peer-source-x11 555
smoke-x11-motion 555
smoke-bind-loopback.so 555
smoke-server-launcher 555
production-viewer-file-tests 555
LAYOUT
    "$CLIENT" --host "unix://$SOCK" image rm "$DEV_CHECK_IMAGE_CONFIG_ID" >/dev/null
    stop_docker_authority
    umount "$inputs" || fail 'cannot retire CM file sealed input mount'
    SEALED_INPUTS_MOUNTED=0
    printf 'CM_FILE_REPLAY_VM=pass commit=%s tree=%s builder=%s uid=1000 gid=1000 vm_network=none container_network=none build=guest-disposable cleanup=joined\n' \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$ANDROID_EMULATOR_SOURCE_TREE" "$DEV_CHECK_IMAGE_CONFIG_ID"
}

run_android_peer_build() {
    local build_memory=12g build_memory_bytes=12884901888 build_cpus=4 build_jobs=4
    local build_stage=android-peer-build
    local -a profile_environment=()
    local -a runtime_mounts=()
    if [ "$PEER_BUILD_PROFILE" = bounded ]; then
        build_memory=6g
        build_memory_bytes=6442450944
        build_cpus=2
        build_jobs=2
        build_stage=linux-service-build
        if [ "$SERVICE_ARTIFACT_ONLY" -eq 1 ]; then
            build_stage=linux-service-artifact-build
        fi
        profile_environment+=(--env CARGO_PROFILE_DEV_DEBUG=0)
        printf '%s\n' 727573746465736b2d73657276657231 > "$ROOT/service-check.machine-id"
        chown 1000:1000 "$ROOT/service-check.machine-id"
        chmod 0400 "$ROOT/service-check.machine-id"
        runtime_mounts+=(--mount "type=bind,source=$ROOT/service-check.machine-id,target=/etc/machine-id,readonly,bind-recursive=disabled")
    fi
    local inputs=/mnt/rustdesk-sealed-inputs
    local artifact_output=/mnt/rustdesk-android-artifact-output
    local source_root=$ROOT/android-peer-build-source
    local target=$ROOT/android-peer-build-target
    local flat=$ROOT/android-peer-build-flat
    local output=$ROOT/android-peer-build.out
    local image=$inputs/verifier-images/devcheck.docker.tar.gz
    local source_sha source_before load_output inspect status=0 prepared pending pending_id digest
    local name relative options
    local -a git_builder=(
        setpriv --reuid=1000 --regid=1000 --clear-groups
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C
        GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
        GIT_TERMINAL_PROMPT=0 GIT_NO_REPLACE_OBJECTS=1
    )
    [[ "$ANDROID_EMULATOR_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        && [[ "$ANDROID_EMULATOR_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        && [[ "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android peer source identity is malformed'
    [ -f "$ANDROID_EMULATOR_SOURCE_ARCHIVE" ] && [ ! -L "$ANDROID_EMULATOR_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$ANDROID_EMULATOR_SOURCE_ARCHIVE")" = 4000:4000:400:1 ] \
        || fail 'Android peer source archive metadata differs'
    source_sha="$(sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_sha" = "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Android peer source archive digest differs'
    [ ! -e "$source_root" ] && [ ! -L "$source_root" ] \
        || fail 'Android peer source workspace already exists'
    mkdir -m 0700 "$source_root"
    tar -xf "$ANDROID_EMULATOR_SOURCE_ARCHIVE" --no-same-owner --no-same-permissions -C "$source_root"
    [ -z "$(find "$source_root" -xdev \( ! -type d -a ! -type f \) -print -quit)" ] \
        || fail 'Android peer source contains a non-file entry'
    chown -R 1000:1000 "$source_root"
    "${git_builder[@]}" /usr/bin/git -c init.defaultBranch=master -C "$source_root" init -q
    "${git_builder[@]}" /usr/bin/git -C "$source_root" add -f -- .
    [ "$("${git_builder[@]}" /usr/bin/git -C "$source_root" write-tree)" = "$ANDROID_EMULATOR_SOURCE_TREE" ] \
        || fail 'Android peer source archive tree differs from the admitted commit'
    rm -rf -- "$source_root/.git"
    source_before="$(sha256sum "$source_root/scripts/pins.env" \
        "$source_root/scripts/smoke-server-stage.sh" "$source_root/scripts/android-peer-artifact.py" \
        "$source_root/scripts/publish-artifact-result.py" "$source_root/Cargo.lock")"


    mkdir "$inputs" "$artifact_output"
    mount -t virtiofs -o ro,nodev,nosuid rustdesk-sealed-inputs "$inputs" \
        || fail 'cannot mount sealed Android peer inputs'
    SEALED_INPUTS_MOUNTED=1
    options="$(findmnt -n -o OPTIONS --target "$inputs")"
    for option in ro nodev nosuid; do
        case ",$options," in *,$option,*) ;; *) fail "Android peer input mount lacks $option" ;; esac
    done
    mount -t virtiofs -o rw,nodev,nosuid,noexec rustdesk-android-artifact-output "$artifact_output" \
        || fail 'cannot mount Android peer output'
    ANDROID_ARTIFACT_OUTPUT_MOUNTED=1
    options="$(findmnt -n -o OPTIONS --target "$artifact_output")"
    for option in rw nodev nosuid noexec; do
        case ",$options," in *,$option,*) ;; *) fail "Android peer output mount lacks $option" ;; esac
    done
    [ "$(stat -c '%u:%g:%a' -- "$artifact_output")" = 1000:1000:700 ] \
        && [ -z "$(find "$artifact_output" -mindepth 1 -maxdepth 1 -print -quit)" ] \
        || fail 'Android peer output was not private and empty at handoff'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$image")" = "1000:1000:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        && [ "$(sha256sum "$image" | awk '{ print $1 }')" = "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'Android peer builder archive differs'
    load_output="$(setpriv --reuid=1000 --regid=1000 --clear-groups \
        env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
        DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
        python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
            --archive "$image" --archive-sha "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
            --archive-size "$SIZE_DEV_CHECK_IMAGE_ARCHIVE" --role devcheck \
            --expected-id "$DEV_CHECK_IMAGE_ID" --base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}" \
            --dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE" --dpkg-sha "$SHA256_DEV_CHECK_DPKG_MANIFEST" \
            --cargo-sha "$SHA256_DEV_CHECK_CARGO" --rustc-sha "$SHA256_DEV_CHECK_RUSTC" \
            --debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT" --security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT" \
            --source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH" --config-id "$DEV_CHECK_IMAGE_CONFIG_ID" \
            --manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID")" \
        || fail 'Android peer builder verification/load failed'
    [ "$load_output" = "loaded and verified devcheck $DEV_CHECK_IMAGE_ID" ] \
        || fail 'Android peer builder load receipt differs'
    install -d -o 1000 -g 1000 -m 0700 "$target" "$flat"
    printf 'ANDROID_PEER_BUILD_STAGE=begin commit=%s tree=%s builder=%s\n' \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$ANDROID_EMULATOR_SOURCE_TREE" "$DEV_CHECK_IMAGE_CONFIG_ID"
    CONTAINER_ID="$("$CLIENT" --host "unix://$SOCK" create \
        --name rustdesk-android-peer-artifact-build --pull=never --network=none --read-only \
        --user 1000:1000 --pids-limit=1024 --memory="$build_memory" --memory-swap="$build_memory" --cpus="$build_cpus" \
        --ulimit nofile=8192:8192 --ulimit core=0:0 \
        --cap-drop=ALL --security-opt=no-new-privileges --security-opt=apparmor=docker-default \
        --tmpfs /tmp:rw,exec,nosuid,nodev,mode=1777,size=2g \
        --env HOME=/tmp/android-peer-build --env CARGO_HOME=/tmp/smoke-cargo-home \
        --env CARGO_TARGET_DIR=/smoke-target --env CARGO_INCREMENTAL=0 --env "CARGO_BUILD_JOBS=$build_jobs" \
        "${profile_environment[@]}" \
        --env CARGO_NET_OFFLINE=true --env CARGO_NET_RETRY=0 \
        --env "RUSTUP_TOOLCHAIN=${RUST_VERSION}.0-x86_64-unknown-linux-gnu" \
        --env "SMOKE_EXPECTED_RUSTUP_TOOLCHAIN=${RUST_VERSION}.0-x86_64-unknown-linux-gnu" \
        --env "SMOKE_EXPECTED_VENDOR_CLOSURE_SHA256=$SHA256_CARGO_VENDOR_CLOSURE_V1" \
        --env "SMOKE_EXPECTED_VENDOR_CONFIG_SHA256=$SHA256_CARGO_VENDOR_CONFIG" \
        --mount "type=bind,source=$source_root,target=/work,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$inputs,target=/online,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$target,target=/smoke-target,bind-recursive=disabled" \
        "${runtime_mounts[@]}" \
        --workdir /work "$DEV_CHECK_IMAGE_CONFIG_ID" \
        /bin/bash --noprofile --norc /work/scripts/smoke-server-stage.sh "$build_stage")"
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'Android peer build container ID is malformed'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.Config.User}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}|{{json .HostConfig.PortBindings}}|{{json .HostConfig.Devices}}' "$CONTAINER_ID")"
    [ "$inspect" = "none|true|1000:1000|$build_memory_bytes|$build_memory_bytes|${build_cpus}000000000|1024|[\"ALL\"]|[\"no-new-privileges\",\"apparmor=docker-default\"]|{}|[]" ] \
        || fail 'Android peer build confinement differs'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.UTSMode}}|{{.HostConfig.CgroupnsMode}}' "$CONTAINER_ID")"
    [ "$inspect" = 'false||private||private' ] || fail 'Android peer build namespace authority differs'
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" 2>&1 \
        | /usr/bin/tee "$output" || status=$?
    [ "$status" -eq 0 ] && [ "$(stat -c '%s' -- "$output")" -le 4194304 ] \
        || { tail -n 200 "$output" >&2; fail "Android peer build failed: $status"; }
    [ "$(grep -Fc 'ANDROID_PEER_BUILD=pass server=production auth=cpace source=x11-changing files=7 network=none' "$output")" -eq 1 ] \
        || fail 'Android peer build receipt differs'
    if [ "$SERVICE_ARTIFACT_ONLY" -eq 1 ]; then
        [ "$(grep -Fxc 'LINUX_SERVICE_ARTIFACT_BUILD=pass files=7 product=not-run' "$output")" -eq 1 ] \
            || fail 'Linux service artifact-only build result differs'
    elif [ "$PEER_BUILD_PROFILE" = bounded ]; then
        [ "$(grep -Fxc 'FILE_TYPE_REPLAY=pass auth=cpace session=filetransfer unsupported=7 job=17013 generic=150001-bytes digest=confirmed done=once barrier=passed network=container-loopback cleanup=server-joined' "$output")" -eq 1 ] \
            || fail 'Linux service peer file-type admission result differs'
        [ "$(grep -Fxc 'FILE_SOURCE_REPLAY=pass auth=cpace session=filetransfer swap=after-admission first=150001-bytes error=once file=1 false_done=absent restored=2 barrier=passed recovery=150001-bytes cleanup=server-joined' "$output")" -eq 1 ] \
            || fail 'Linux service peer source-replacement result differs'
    fi
    [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || fail 'Android peer build did not exit cleanly'
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    while IFS=' ' read -r name relative; do
        [ -f "$target/$relative" ] && [ ! -L "$target/$relative" ] \
            || fail "Android peer output is not a regular file: $relative"
        install -o 1000 -g 1000 -m 0400 -- "$target/$relative" "$flat/$name"
    done <<'LAYOUT'
rustdesk debug/rustdesk
seed_password debug/examples/seed_password
probe_client debug/examples/probe_client
smoke_readiness debug/examples/smoke_readiness
flutter-peer-source-x11 flutter-peer-source-x11
smoke-bind-loopback.so smoke-bind-loopback.so
smoke-server-launcher smoke-server-launcher
LAYOUT
    chmod 0500 "$flat"
    prepared="$(setpriv --reuid=1000 --regid=1000 --clear-groups \
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
        python3 -I -S "$source_root/scripts/android-peer-artifact.py" prepare \
            --root "$flat" --root-identity "$(stat -c '%d:%i' -- "$flat")" \
            --parent "$artifact_output" --parent-identity "$(stat -c '%d:%i' -- "$artifact_output")" \
            --source-commit "$ANDROID_EMULATOR_SOURCE_COMMIT" --source-tree "$ANDROID_EMULATOR_SOURCE_TREE" \
            --builder-config "$DEV_CHECK_IMAGE_CONFIG_ID" --vendor-closure "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            --vendor-config "$SHA256_CARGO_VENDOR_CONFIG" \
            --rust-toolchain "${RUST_VERSION}.0-x86_64-unknown-linux-gnu")" \
        || fail 'Android peer capsule preparation failed'
    [[ "$prepared" =~ ^(\.android-peer-pending-[0-9a-f]{64})\ ([0-9]+:[0-9]+)\ ([0-9a-f]{64})$ ]] \
        || fail 'Android peer capsule preparation result is malformed'
    pending=${BASH_REMATCH[1]}
    pending_id=${BASH_REMATCH[2]}
    digest=${BASH_REMATCH[3]}
    [ "$(stat -c '%d:%i' -- "$artifact_output/$pending")" = "$pending_id" ] \
        || fail 'Android peer prepared root identity changed'
    [ "$source_before" = "$(sha256sum "$source_root/scripts/pins.env" \
        "$source_root/scripts/smoke-server-stage.sh" "$source_root/scripts/android-peer-artifact.py" \
        "$source_root/scripts/publish-artifact-result.py" "$source_root/Cargo.lock")" ] \
        && [ "$(sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | awk '{ print $1 }')" = "$source_sha" ] \
        || fail 'Android peer source changed during build'
    "$CLIENT" --host "unix://$SOCK" image rm "$DEV_CHECK_IMAGE_CONFIG_ID" >/dev/null
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        && [ -z "$("$CLIENT" --host "unix://$SOCK" image ls -aq)" ] \
        || fail 'Android peer build left a container or image'
    stop_docker_authority
    umount "$artifact_output"
    ANDROID_ARTIFACT_OUTPUT_MOUNTED=0
    umount "$inputs"
    SEALED_INPUTS_MOUNTED=0
    printf 'ANDROID_PEER_ARTIFACT_PREPARED=pass commit=%s tree=%s pending=%s manifest_sha256=%s builder=%s vendor=%s rust=1.75.0 files=7 network=none cleanup=joined\n' \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$ANDROID_EMULATOR_SOURCE_TREE" "$pending" "$digest" \
        "$DEV_CHECK_IMAGE_CONFIG_ID" "$SHA256_CARGO_VENDOR_CLOSURE_V1"
}

provision_android_kvm() {
    /usr/bin/timeout --signal=TERM --kill-after=2s 5s \
        /usr/bin/python3 -I -S - "$EXPECTED_KERNEL_RELEASE" <<'PY'
import os
import stat
import sys

if (os.geteuid(), os.getegid()) != (0, 0) or os.uname().release != sys.argv[1]:
    raise SystemExit("Android KVM provisioning requires the authenticated guest kernel and root")
if "rustdesk.verifier_vm=1" not in open("/proc/cmdline").read().split():
    raise SystemExit("Android KVM provisioning has no guest authority")
if open("/sys/devices/virtual/misc/kvm/dev").read().strip() != "10:232":
    raise SystemExit("Android KVM is not the guest kernel's virtual misc device")
parent = os.lstat("/dev")
if not stat.S_ISDIR(parent.st_mode) or parent.st_uid != 0 or parent.st_mode & 0o022:
    raise SystemExit("Android KVM device parent authority differs")
descriptor = os.open("/dev/kvm", os.O_RDWR | os.O_NONBLOCK | os.O_NOFOLLOW | os.O_CLOEXEC)
try:
    before = os.fstat(descriptor)
    if (not stat.S_ISCHR(before.st_mode) or before.st_uid != 0 or before.st_nlink != 1
            or stat.S_IMODE(before.st_mode) != 0o660 or before.st_rdev != os.makedev(10, 232)):
        raise SystemExit("Android KVM guest device authority differs")
    if any(name.startswith("system.posix_acl_") for name in os.listxattr(descriptor)):
        raise SystemExit("Android KVM guest device has an ACL")
    os.fchown(descriptor, 0, 1000)
    after = os.fstat(descriptor)
    path = os.lstat("/dev/kvm")
    if (after.st_dev, after.st_ino, after.st_uid, after.st_gid, after.st_mode, after.st_nlink) != (
            before.st_dev, before.st_ino, 0, 1000, before.st_mode, 1) or path != after:
        raise SystemExit("Android KVM guest device grant changed identity or authority")
finally:
    os.close(descriptor)
print("ANDROID_KVM_DEVICE=ready scope=guest-virtual owner=0:1000 mode=660 rdev=10:232")
PY
    setpriv --reuid=4001 --regid=4001 --clear-groups \
        /usr/bin/timeout --signal=TERM --kill-after=2s 5s \
        /usr/bin/python3 -I -S - <<'PY'
import errno
import os

try:
    descriptor = os.open("/dev/kvm", os.O_RDWR | os.O_NONBLOCK | os.O_NOFOLLOW | os.O_CLOEXEC)
except OSError as error:
    if error.errno != errno.EACCES:
        raise
else:
    os.close(descriptor)
    raise SystemExit("Foreign guest principal acquired Android KVM authority")
print("ANDROID_KVM_FOREIGN=refused uid=4001 gid=4001 reason=kernel-access-denied")
PY
}

run_android_emulator_boot() {
    local inputs=/mnt/rustdesk-sealed-inputs
    local source_root=$ROOT/android-emulator-source
    local output=$ROOT/android-emulator-boot.out
    local emulator_archive=$inputs/candidates/android-emulator/emulator-linux_x64-${ANDROID_EMULATOR_ARCHIVE_BUILD}.zip
    local system_archive=$inputs/candidates/android-emulator/x86_64-${ANDROID_EMULATOR_SYSTEM_IMAGE_API}_r${ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE_REVISION}.zip
    local adb=$inputs/inputs/android-sdk/platform-tools/adb
    local runtime_archive=$inputs/inputs/verifier-images/devcheck.docker.tar.gz
    local source_archive_sha source_before inputs_before input_mount_options
    local load_output inspect namespace_inspect device_inspect container_status=0
    local renderer_receipt result_line kvm_receipt
    local memory_gib=12 memory_bytes=12884901888
    local -a storage_probe_args=()
    local -a renderer_lines=() result_lines=()

    [[ "$ANDROID_EMULATOR_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Android emulator boot source commit is malformed'
    [[ "$ANDROID_EMULATOR_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Android emulator boot source tree is malformed'
    [[ "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android emulator boot source archive digest is malformed'
    [ -f "$ANDROID_EMULATOR_SOURCE_ARCHIVE" ] \
        && [ ! -L "$ANDROID_EMULATOR_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$ANDROID_EMULATOR_SOURCE_ARCHIVE")" = \
             4000:4000:400:1 ] \
        || fail 'Android emulator boot source archive metadata differs'
    source_archive_sha="$(sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_archive_sha" = "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Android emulator boot source archive digest differs'

    rm -rf -- "$source_root"
    mkdir "$source_root"
    tar -xf "$ANDROID_EMULATOR_SOURCE_ARCHIVE" \
        --no-same-owner --no-same-permissions -C "$source_root" \
        || fail 'cannot extract the exact Android emulator boot source archive'
    [ -z "$(find "$source_root" -mindepth 1 \
        ! -type d ! -type f ! -type l -print -quit)" ] \
        || fail 'Android emulator boot source archive contains a special entry'
    /usr/bin/git -c init.defaultBranch=master -C "$source_root" init -q \
        || fail 'cannot create the Android emulator source index'
    /usr/bin/git -C "$source_root" add -f -- . \
        || fail 'cannot index the exact Android emulator source'
    [ "$(/usr/bin/git -C "$source_root" write-tree)" = \
      "$ANDROID_EMULATOR_SOURCE_TREE" ] \
        || fail 'Android emulator source archive tree differs from the admitted commit'
    rm -rf -- "$source_root/.git"
    [ "$(sha256sum "$source_root/scripts/smoke-verifier-vm-authority-guest.sh" \
              | awk '{ print $1 }')" = \
      "$(sha256sum "${BASH_SOURCE[0]}" | awk '{ print $1 }')" ] \
        || fail 'Android emulator source archive differs from its guest bootstrap'
    [ "$(stat -c '%a:%h' -- \
        "$source_root/scripts/smoke-android-emulator-boot.sh")" = 700:1 ] \
        || fail 'Android emulator boot workload metadata differs'
    source_before="$source_archive_sha:$(sha256sum \
        "$source_root/scripts/pins.env" \
        "$source_root/scripts/smoke-android-emulator-boot.sh")"
    chown -R 1000:1000 "$source_root"

    mkdir "$inputs"
    mount -t virtiofs -o ro,nodev,nosuid,noexec rustdesk-sealed-inputs "$inputs" \
        || fail 'cannot mount the sealed Android emulator input authority'
    SEALED_INPUTS_MOUNTED=1
    input_mount_options="$(findmnt -n -o OPTIONS --target "$inputs")" \
        || fail 'sealed Android emulator input mount is absent'
    case ",$input_mount_options," in *,ro,*) ;; *) fail 'sealed Android emulator inputs are writable' ;; esac
    case ",$input_mount_options," in *,nodev,*) ;; *) fail 'sealed Android emulator inputs permit devices' ;; esac
    case ",$input_mount_options," in *,nosuid,*) ;; *) fail 'sealed Android emulator inputs permit set-user-ID execution' ;; esac
    case ",$input_mount_options," in *,noexec,*) ;; *) fail 'sealed Android emulator inputs permit direct execution' ;; esac

    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$emulator_archive")" = \
      "1000:1000:400:1:$SIZE_ANDROID_EMULATOR_LINUX_X64" ] \
        && [ "$(sha256sum "$emulator_archive" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_EMULATOR_LINUX_X64" ] \
        || fail 'sealed Android emulator archive differs'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$system_archive")" = \
      "1000:1000:400:1:$SIZE_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64" ] \
        && [ "$(sha256sum "$system_archive" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64" ] \
        || fail 'sealed Android system-image archive differs'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$adb")" = \
      "1000:1000:555:1:$SIZE_ANDROID_PLATFORM_TOOLS_ADB_37_0_1" ] \
        && [ "$(sha256sum "$adb" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_PLATFORM_TOOLS_ADB_37_0_1" ] \
        || fail 'sealed Android adb executable differs'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$runtime_archive")" = \
      "1000:1000:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        && [ "$(sha256sum "$runtime_archive" | awk '{ print $1 }')" = \
             "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'sealed emulator runtime image archive differs'
    inputs_before="$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$emulator_archive" "$system_archive" "$adb" "$runtime_archive"):$({ \
        sha256sum "$emulator_archive" "$system_archive" "$adb" "$runtime_archive"; \
    })"

    load_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
                --archive "$runtime_archive" \
                --archive-sha "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
                --archive-size "$SIZE_DEV_CHECK_IMAGE_ARCHIVE" \
                --role devcheck \
                --expected-id "$DEV_CHECK_IMAGE_ID" \
                --base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}" \
                --dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE" \
                --dpkg-sha "$SHA256_DEV_CHECK_DPKG_MANIFEST" \
                --cargo-sha "$SHA256_DEV_CHECK_CARGO" \
                --rustc-sha "$SHA256_DEV_CHECK_RUSTC" \
                --debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT" \
                --security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT" \
                --source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH" \
                --config-id "$DEV_CHECK_IMAGE_CONFIG_ID" \
                --manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID"
    )" || fail 'certified emulator runtime image verification/load failed'
    [ "$load_output" = "loaded and verified devcheck $DEV_CHECK_IMAGE_ID" ] \
        || fail "emulator runtime image receipt differs: $load_output"

    if [ "$ANDROID_STORAGE_TESTS" -eq 1 ]; then
        local builder_archive=$inputs/inputs/build-images/android-builder.docker.tar.gz
        local probe_root=$ROOT/android-storage-key-probe
        local build_output=$ROOT/android-storage-key-build.out
        local probe_sources_before probe_apk_sha256
        probe_sources_before="$(sha256sum \
            "$source_root/scripts/build-android-storage-key-test.sh" \
            "$source_root/scripts/AndroidStorageKeyInstrumentation.java" \
            "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/MobileAtRestStorageKey.kt")"
        load_output="$(
            setpriv --reuid=1000 --regid=1000 --clear-groups \
                env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
                DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
                python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
                    --archive "$builder_archive" --archive-sha "$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE" \
                    --archive-size "$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE" --role android-builder \
                    --expected-id "$ANDROID_BUILDER_IMAGE_ID" \
                    --base "ubuntu:24.04@${SHA256_BASEIMAGE_UBUNTU_2404}" \
                    --dockerfile-sha "$SHA256_ANDROID_BUILDER_CERTIFICATION_DOCKERFILE" \
                    --recipe-sha "$SHA256_ANDROID_BUILDER_DOCKERFILE" \
                    --dpkg-sha "$SHA256_ANDROID_BUILDER_DPKG_MANIFEST" \
                    --bootstrap-image-id "$ANDROID_BUILDER_BOOTSTRAP_IMAGE_ID" \
                    --bootstrap-manifest-id "$ANDROID_BUILDER_BOOTSTRAP_MANIFEST_ID" \
                    --source-date-epoch "$SOURCE_DATE_EPOCH_PIN" \
                    --config-id "$ANDROID_BUILDER_CONFIG_ID" --manifest-id "$ANDROID_BUILDER_MANIFEST_ID"
        )" || fail 'storage-key probe builder image admission failed'
        [ "$load_output" = "loaded and verified android-builder $ANDROID_BUILDER_IMAGE_ID" ] || fail 'storage-key builder receipt differs'
        install -d -o 1000 -g 1000 -m 0700 "$probe_root"
        CONTAINER_ID="$("$CLIENT" --host "unix://$SOCK" create \
            --name rustdesk-android-storage-key-build --pull=never --network=none --read-only \
            --user 1000:1000 --pids-limit=256 --memory=1g --memory-swap=1g --cpus=2 \
            --ulimit nofile=4096:4096 --ulimit core=0:0 --cap-drop=ALL \
            --security-opt=no-new-privileges --security-opt=apparmor=docker-default \
            --mount "type=bind,source=$source_root,target=/source,readonly,bind-recursive=disabled" \
            --mount "type=bind,source=$inputs/inputs,target=/online,readonly,bind-recursive=disabled" \
            --mount "type=bind,source=$probe_root,target=/artifact,bind-recursive=disabled" \
            --tmpfs /tmp:rw,exec,nosuid,nodev,size=512m,mode=700,uid=1000,gid=1000 \
            "$ANDROID_BUILDER_CONFIG_ID" /bin/bash --noprofile --norc /source/scripts/build-android-storage-key-test.sh)"
        [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'storage-key build container identity differs'
        "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" >"$build_output" 2>&1 \
            || { tail -n 100 "$build_output" >&2; fail 'storage-key probe compilation failed'; }
        [ "$(stat -c %s "$build_output")" -le 1048576 ] || fail 'storage-key build output exceeds bound'
        [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] || fail 'storage-key builder did not retire'
        "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
        CONTAINER_ID=
        "$CLIENT" --host "unix://$SOCK" image rm "$ANDROID_BUILDER_CONFIG_ID" >/dev/null
        [ "$(stat -c '%u:%g:%a:%h' "$probe_root/storage-key-probe.apk")" = 1000:1000:400:1 ] || fail 'storage-key probe APK authority differs'
        probe_apk_sha256="$(sha256sum "$probe_root/storage-key-probe.apk" | cut -d ' ' -f 1)"
        [ "$(grep -Ec "^ANDROID_STORAGE_KEY_BUILD=pass apk_sha256=$probe_apk_sha256 kotlin_sha256=[0-9a-f]{64} fixture_sha256=[0-9a-f]{64} android_jar_sha256=[0-9a-f]{64} kotlin=2.2.21 target=api34 uid=1000 network=none$" "$build_output")" -eq 1 ] || fail 'storage-key build receipt differs'
        grep '^ANDROID_STORAGE_KEY_' "$build_output"
        storage_probe_args=(--mount "type=bind,source=$probe_root,target=/storage-probe,readonly,bind-recursive=disabled"
            --env ANDROID_STORAGE_KEY_PROBE=/storage-probe/storage-key-probe.apk)
        memory_gib=8
        memory_bytes=8589934592
    fi

    CONTAINER_ID="$(
        "$CLIENT" --host "unix://$SOCK" create \
            --name rustdesk-android-emulator-boot \
            --pull=never \
            --network=none \
            --read-only \
            --pids-limit=768 \
            --memory="${memory_gib}g" \
            --memory-swap="${memory_gib}g" \
            --cpus=4 \
            --shm-size=1g \
            --ulimit nofile=8192:8192 \
            --ulimit core=0:0 \
            --cap-drop=ALL \
            --security-opt=no-new-privileges \
            --security-opt=apparmor=docker-default \
            --user 1000:1000 \
            --device /dev/kvm:/dev/kvm:rw \
            --mount "type=bind,source=$source_root,target=/source,readonly" \
            --mount "type=bind,source=$emulator_archive,target=/inputs/emulator.zip,readonly" \
            --mount "type=bind,source=$system_archive,target=/inputs/system-image.zip,readonly" \
            --mount "type=bind,source=$adb,target=/inputs/adb,readonly" \
            "${storage_probe_args[@]}" \
            --tmpfs /tmp:rw,exec,nosuid,nodev,size=10g,mode=700,uid=1000,gid=1000 \
            --workdir /source \
            "$DEV_CHECK_IMAGE_CONFIG_ID" \
            /bin/bash --noprofile --norc \
                /source/scripts/smoke-android-emulator-boot.sh \
                /inputs/emulator.zip /inputs/system-image.zip /inputs/adb \
                /tmp/android-emulator-boot
    )"
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android emulator boot container ID is malformed'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.Config.User}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{.HostConfig.ShmSize}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}' \
        "$CONTAINER_ID")"
    [ "$inspect" = \
      "none|true|1000:1000|$memory_bytes|$memory_bytes|4000000000|768|1073741824|[\"ALL\"]|[\"no-new-privileges\",\"apparmor=docker-default\"]" ] \
        || fail "Android emulator boot container authority differs: $inspect"
    namespace_inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.UTSMode}}|{{.HostConfig.CgroupnsMode}}|{{json .HostConfig.PortBindings}}' \
        "$CONTAINER_ID")"
    [ "$namespace_inspect" = 'false||private||private|{}' ] \
        || fail "Android emulator container namespace/port authority differs: $namespace_inspect"
    device_inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{json .HostConfig.Devices}}' "$CONTAINER_ID")"
    python3 -I -S - "$device_inspect" <<'PY' \
        || fail 'Android emulator boot container device authority differs'
import json
import sys

expected = [{"PathOnHost": "/dev/kvm", "PathInContainer": "/dev/kvm", "CgroupPermissions": "rw"}]
if json.loads(sys.argv[1]) != expected:
    raise SystemExit("Android runtime requires exactly the guest KVM read/write mapping")
PY
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" \
        >"$output" 2>&1 || container_status=$?
    [ "$container_status" -eq 0 ] \
        || { sed -n '1,80p' "$output" >&2; tail -n 200 "$output" >&2; fail "Android emulator boot exited with status $container_status"; }
    [ "$(stat -c '%s' -- "$output")" -le 262144 ] \
        || fail 'Android emulator boot output exceeds its bound'
    if [ "$ANDROID_STORAGE_TESTS" -eq 1 ]; then
        [ "$(grep -Fxc 'ANDROID_STORAGE_KEY_NATIVE=pass cases=8 processes=2 provider=AndroidKeyStore uid=application apk=source-bound cleanup=uninstalled' "$output")" -eq 1 ] || fail 'native storage-key receipt differs'
        [ "$probe_sources_before" = "$(sha256sum \
            "$source_root/scripts/build-android-storage-key-test.sh" \
            "$source_root/scripts/AndroidStorageKeyInstrumentation.java" \
            "$source_root/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/MobileAtRestStorageKey.kt")" ] || fail 'storage-key source changed'
        [ "$probe_apk_sha256" = "$(sha256sum "$probe_root/storage-key-probe.apk" | cut -d ' ' -f 1)" ] || fail 'storage-key APK changed'
        grep 'ANDROID_STORAGE_KEY_' "$output"
        rm -rf -- "$probe_root"
    fi
    mapfile -t renderer_lines < <(grep -E \
        '^ANDROID_EMULATOR_RENDERER=pass requested=swiftshader observed=swiftshader angle=(present|absent) gles_sha256=[0-9a-f]{64}$' \
        "$output" || true)
    [ "${#renderer_lines[@]}" -eq 1 ] \
        || { tail -n 200 "$output" >&2; fail 'Android renderer receipt is absent or duplicated'; }
    [ "$(grep -c '^ANDROID_EMULATOR_RENDERER=' "$output")" -eq 1 ] \
        || { tail -n 200 "$output" >&2; fail 'Android renderer receipt is malformed or duplicated'; }
    renderer_receipt=${renderer_lines[0]}
    for kvm_receipt in \
        'ANDROID_EMULATOR_KVM_API=pass scope=guest-virtual api=12 vm_create=closed uid=1000 gid=1000' \
        'ANDROID_EMULATOR_KVM_EXECUTION=pass backend=kvm scope=nested-guest vm_fds=1 vcpu_fds=2'; do
        [ "$(grep -Fxc "$kvm_receipt" "$output")" -eq 1 ] \
            || fail 'Android emulator boot KVM evidence is absent or duplicated'
        printf '%s\n' "$kvm_receipt"
    done
    mapfile -t result_lines < <(grep -E \
        '^ANDROID_EMULATOR_BOOT=pass emulator=37\.1\.11 api=34 abi=x86_64 acceleration=kvm-nested gpu=swiftshader framebuffer=(480x800|800x480) selinux=Enforcing vm_network=none container_network=none cleanup=joined$' \
        "$output" || true)
    [ "${#result_lines[@]}" -eq 1 ] \
        || { tail -n 200 "$output" >&2; fail 'Android emulator boot receipt is absent or duplicated'; }
    result_line=${result_lines[0]}
    [ "$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || fail 'Android emulator boot container did not exit cleanly'
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    "$CLIENT" --host "unix://$SOCK" image rm "$DEV_CHECK_IMAGE_CONFIG_ID" >/dev/null

    [ "$source_before" = \
      "$source_archive_sha:$(sha256sum \
          "$source_root/scripts/pins.env" \
          "$source_root/scripts/smoke-android-emulator-boot.sh")" ] \
        || fail 'Android emulator boot source inputs changed during execution'
    [ "$(sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | awk '{ print $1 }')" = \
      "$source_archive_sha" ] \
        || fail 'Android emulator boot source archive changed during execution'
    [ "$inputs_before" = \
      "$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
          "$emulator_archive" "$system_archive" "$adb" "$runtime_archive"):$({ \
          sha256sum "$emulator_archive" "$system_archive" "$adb" "$runtime_archive"; \
      })" ] \
        || fail 'sealed Android emulator inputs changed during execution'
    stop_docker_authority
    umount "$inputs" || fail 'cannot retire the sealed Android emulator input mount'
    SEALED_INPUTS_MOUNTED=0
    printf '%s\n' "$renderer_receipt" "$result_line"
    printf 'ANDROID_EMULATOR_BOOT_VM=pass commit=%s tree=%s emulator=%s api=%s abi=x86_64 acceleration=kvm-nested gpu=swiftshader runtime_index=%s runtime_config=%s uid=1000 gid=1000 vm_network=none container_network=none inputs=readonly-landlocked root=readonly caps=none nnp=on apparmor=docker-default cleanup=joined\n' \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$ANDROID_EMULATOR_SOURCE_TREE" \
        "$ANDROID_EMULATOR_VERSION" "$ANDROID_EMULATOR_SYSTEM_IMAGE_API" \
        "$DEV_CHECK_IMAGE_ID" "$DEV_CHECK_IMAGE_CONFIG_ID"
}

run_android_emulator_app() {
    local inputs=/mnt/rustdesk-sealed-inputs
    local artifact_output=/mnt/rustdesk-android-artifact-output
    local artifact_destination=android-x86_64-test
    local source_root=$ROOT/android-emulator-app-source
    local source_copy=$ROOT/android-emulator-app-exact-source.tar
    local online_mount=$source_root/online
    local output=$ROOT/android-emulator-app.out
    local emulator_archive=$inputs/candidates/android-emulator/emulator-linux_x64-${ANDROID_EMULATOR_ARCHIVE_BUILD}.zip
    local system_archive=$inputs/candidates/android-emulator/x86_64-${ANDROID_EMULATOR_SYSTEM_IMAGE_API}_r${ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE_REVISION}.zip
    local x86_std=$inputs/candidates/android-emulator/rust-std-1.75-x86_64-linux-android.tar.xz
    local x86_vcpkg=$inputs/candidates/android-emulator/vcpkg/installed/x64-android
    local adb=$inputs/inputs/android-sdk/platform-tools/adb
    local builder_archive=$inputs/inputs/build-images/android-builder.docker.tar.gz
    local runtime_archive=$inputs/inputs/verifier-images/devcheck.docker.tar.gz
    local source_archive_sha input_mount_options online_mount_options artifact_mount_options
    local builder_load runtime_load workload_status=0 source_before
    local apk_receipt test_receipt renderer_receipt smoke_receipt runtime_receipt prepared_receipt
    local check_receipt apk_sha256 test_sha256
    local -a git_builder=(
        setpriv --reuid=1000 --regid=1000 --clear-groups
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C
        GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
        GIT_CONFIG_SYSTEM=/dev/null GIT_TERMINAL_PROMPT=0
        GIT_NO_REPLACE_OBJECTS=1
    )

    [[ "$ANDROID_EMULATOR_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Android emulator app source commit is malformed'
    [[ "$ANDROID_EMULATOR_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Android emulator app source tree is malformed'
    [[ "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android emulator app source archive digest is malformed'
    [ -f "$ANDROID_EMULATOR_SOURCE_ARCHIVE" ] \
        && [ ! -L "$ANDROID_EMULATOR_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$ANDROID_EMULATOR_SOURCE_ARCHIVE")" = \
             4000:4000:400:1 ] \
        || fail 'Android emulator app source archive metadata differs'
    source_archive_sha="$(sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_archive_sha" = "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Android emulator app source archive digest differs'

    rm -rf -- "$source_root"
    mkdir "$source_root"
    tar -xf "$ANDROID_EMULATOR_SOURCE_ARCHIVE" \
        --no-same-owner --no-same-permissions -C "$source_root" \
        || fail 'cannot extract the exact Android emulator app source archive'
    [ -z "$(find "$source_root" -xdev \
        \( ! -type d -a ! -type f \) -print -quit)" ] \
        || fail 'Android emulator app source archive contains a non-file entry'
    chown -R 1000:1000 "$source_root"
    "${git_builder[@]}" /usr/bin/git -c init.defaultBranch=master \
        -C "$source_root" init -q \
        || fail 'cannot initialize the Android emulator app source index'
    "${git_builder[@]}" /usr/bin/git -C "$source_root" add -f -- . \
        || fail 'cannot index the exact Android emulator app source'
    [ "$("${git_builder[@]}" /usr/bin/git -C "$source_root" write-tree)" = \
      "$ANDROID_EMULATOR_SOURCE_TREE" ] \
        || fail 'Android emulator app source archive tree differs from the admitted commit'
    rm -rf -- "$source_root/.git"
    [ "$(stat -c '%u:%g:%a:%h' -- \
        "$source_root/scripts/android-emulator-app-check.sh" \
        "$source_root/scripts/android-apk-build.sh" \
        "$source_root/scripts/smoke-android-emulator-boot.sh" \
        "$source_root/scripts/verify-android-emulator-apk.py" \
        "$source_root/scripts/publish-artifact-result.py")" = \
      $'1000:1000:700:1\n1000:1000:700:1\n1000:1000:700:1\n1000:1000:700:1\n1000:1000:700:1' ] \
        || fail 'Android emulator app workload metadata differs'
    source_before="$source_archive_sha:$(sha256sum \
        "$source_root/scripts/pins.env" \
        "$source_root/scripts/android-emulator-app-check.sh" \
        "$source_root/scripts/android-apk-build.sh" \
        "$source_root/scripts/smoke-android-emulator-boot.sh" \
        "$source_root/scripts/verify-android-emulator-apk.py" \
        "$source_root/scripts/publish-artifact-result.py")"

    install -o 1000 -g 1000 -m 0400 -- \
        "$ANDROID_EMULATOR_SOURCE_ARCHIVE" "$source_copy"
    [ "$(sha256sum "$source_copy" | awk '{ print $1 }')" = "$source_archive_sha" ] \
        || fail 'private Android emulator app source copy differs'

    mkdir "$inputs"
    mount -t virtiofs -o ro,nodev,nosuid rustdesk-sealed-inputs "$inputs" \
        || fail 'cannot mount the sealed Android emulator app input authority'
    SEALED_INPUTS_MOUNTED=1
    input_mount_options="$(findmnt -n -o OPTIONS --target "$inputs")" \
        || fail 'sealed Android emulator app input mount is absent'
    case ",$input_mount_options," in *,ro,*) ;; *) fail 'sealed Android emulator app inputs are writable' ;; esac
    case ",$input_mount_options," in *,nodev,*) ;; *) fail 'sealed Android emulator app inputs permit devices' ;; esac
    case ",$input_mount_options," in *,nosuid,*) ;; *) fail 'sealed Android emulator app inputs permit set-user-ID execution' ;; esac
    case ",$input_mount_options," in
        *,noexec,*) fail 'sealed Android emulator app build inputs unexpectedly forbid the authenticated toolchain' ;;
    esac

    mkdir "$artifact_output"
    chown 1000:1000 "$artifact_output"
    mount -t virtiofs -o rw,nodev,nosuid,noexec \
        rustdesk-android-artifact-output "$artifact_output" \
        || fail 'cannot mount the writable Android artifact output authority'
    ANDROID_ARTIFACT_OUTPUT_MOUNTED=1
    artifact_mount_options="$(findmnt -n -o OPTIONS --target "$artifact_output")" \
        || fail 'Android artifact output mount is absent'
    case ",$artifact_mount_options," in *,rw,*) ;; *) fail 'Android artifact output is read-only' ;; esac
    case ",$artifact_mount_options," in *,nodev,*) ;; *) fail 'Android artifact output permits devices' ;; esac
    case ",$artifact_mount_options," in *,nosuid,*) ;; *) fail 'Android artifact output permits set-user-ID execution' ;; esac
    case ",$artifact_mount_options," in *,noexec,*) ;; *) fail 'Android artifact output permits direct execution' ;; esac
    [ "$(stat -c '%u:%g:%a' -- "$artifact_output")" = 1000:1000:700 ] \
        || fail 'Android artifact output metadata differs'
    [ -z "$(find "$artifact_output" -mindepth 1 -maxdepth 1 -print -quit)" ] \
        || fail 'Android artifact output was not empty at handoff'

    mkdir "$online_mount"
    chown 1000:1000 "$online_mount"
    mount --bind "$inputs" "$online_mount" \
        || fail 'cannot project the sealed closure into the Android emulator app source'
    ANDROID_EMULATOR_ONLINE_MOUNTED=1
    mount -o remount,bind,ro,nodev,nosuid "$online_mount" \
        || fail 'cannot make the Android emulator app input projection read-only'
    online_mount_options="$(findmnt -n -o OPTIONS --target "$online_mount")" \
        || fail 'Android emulator app input projection is absent'
    case ",$online_mount_options," in *,ro,*) ;; *) fail 'Android emulator app input projection is writable' ;; esac
    case ",$online_mount_options," in *,nodev,*) ;; *) fail 'Android emulator app input projection permits devices' ;; esac
    case ",$online_mount_options," in *,nosuid,*) ;; *) fail 'Android emulator app input projection permits set-user-ID execution' ;; esac
    case ",$online_mount_options," in
        *,noexec,*) fail 'Android emulator app build projection unexpectedly forbids the authenticated toolchain' ;;
    esac

    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$emulator_archive")" = \
      "1000:1000:400:1:$SIZE_ANDROID_EMULATOR_LINUX_X64" ] \
        && [ "$(sha256sum "$emulator_archive" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_EMULATOR_LINUX_X64" ] \
        || fail 'sealed Android emulator archive differs for app execution'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$system_archive")" = \
      "1000:1000:400:1:$SIZE_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64" ] \
        && [ "$(sha256sum "$system_archive" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64" ] \
        || fail 'sealed Android system-image archive differs for app execution'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$x86_std")" = \
      "1000:1000:400:1:$SIZE_RUST_STD_ANDROID_X86_64_1_75" ] \
        && [ "$(sha256sum "$x86_std" | awk '{ print $1 }')" = \
             "$SHA256_RUST_STD_ANDROID_X86_64_1_75" ] \
        || fail 'sealed x86_64 Android Rust std differs'
    python3 -I -S "$source_root/scripts/online-input-provenance.py" verify-subtree \
        --tree "$x86_vcpkg" \
        --expected "$SHA256_ANDROID_EMULATOR_VCPKG_X64_ANDROID_CLOSURE_V1" \
        || fail 'sealed x86_64 Android vcpkg closure differs'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$adb")" = \
      "1000:1000:555:1:$SIZE_ANDROID_PLATFORM_TOOLS_ADB_37_0_1" ] \
        && [ "$(sha256sum "$adb" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_PLATFORM_TOOLS_ADB_37_0_1" ] \
        || fail 'sealed Android adb executable differs for app execution'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$builder_archive")" = \
      "1000:1000:400:1:$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE" ] \
        && [ "$(sha256sum "$builder_archive" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE" ] \
        || fail 'sealed Android-builder archive differs for app execution'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$runtime_archive")" = \
      "1000:1000:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        && [ "$(sha256sum "$runtime_archive" | awk '{ print $1 }')" = \
             "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'sealed Android runtime archive differs for app execution'

    builder_load="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
                --archive "$builder_archive" \
                --archive-sha "$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE" \
                --archive-size "$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE" \
                --role android-builder \
                --expected-id "$ANDROID_BUILDER_IMAGE_ID" \
                --base "ubuntu:24.04@${SHA256_BASEIMAGE_UBUNTU_2404}" \
                --dockerfile-sha "$SHA256_ANDROID_BUILDER_CERTIFICATION_DOCKERFILE" \
                --recipe-sha "$SHA256_ANDROID_BUILDER_DOCKERFILE" \
                --dpkg-sha "$SHA256_ANDROID_BUILDER_DPKG_MANIFEST" \
                --bootstrap-image-id "$ANDROID_BUILDER_BOOTSTRAP_IMAGE_ID" \
                --bootstrap-manifest-id "$ANDROID_BUILDER_BOOTSTRAP_MANIFEST_ID" \
                --source-date-epoch "$SOURCE_DATE_EPOCH_PIN" \
                --config-id "$ANDROID_BUILDER_CONFIG_ID" \
                --manifest-id "$ANDROID_BUILDER_MANIFEST_ID"
    )" || fail 'certified Android-builder image verification/load failed for app execution'
    [ "$builder_load" = "loaded and verified android-builder $ANDROID_BUILDER_IMAGE_ID" ] \
        || fail "Android-builder image receipt differs for app execution: $builder_load"
    runtime_load="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
                --archive "$runtime_archive" \
                --archive-sha "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
                --archive-size "$SIZE_DEV_CHECK_IMAGE_ARCHIVE" \
                --role devcheck \
                --expected-id "$DEV_CHECK_IMAGE_ID" \
                --base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}" \
                --dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE" \
                --dpkg-sha "$SHA256_DEV_CHECK_DPKG_MANIFEST" \
                --cargo-sha "$SHA256_DEV_CHECK_CARGO" \
                --rustc-sha "$SHA256_DEV_CHECK_RUSTC" \
                --debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT" \
                --security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT" \
                --source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH" \
                --config-id "$DEV_CHECK_IMAGE_CONFIG_ID" \
                --manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID"
    )" || fail 'certified Android runtime image verification/load failed for app execution'
    [ "$runtime_load" = "loaded and verified devcheck $DEV_CHECK_IMAGE_ID" ] \
        || fail "Android runtime image receipt differs for app execution: $runtime_load"

    set +e
    setpriv --reuid=1000 --regid=1000 --clear-groups \
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
        /bin/bash "$source_root/scripts/android-emulator-app-check.sh" \
        "$source_copy" "$source_archive_sha" \
        "$artifact_output" "$artifact_destination" >"$output" 2>&1
    workload_status=$?
    set -e
    [ "$workload_status" -eq 0 ] \
        || { tail -n 320 "$output" >&2; fail "Android emulator app check exited with status $workload_status"; }
    [ "$(stat -c '%s' -- "$output")" -le 2097152 ] \
        || fail 'Android emulator app-check output exceeds its bound'
    apk_receipt="$(grep -E \
        '^ANDROID_EMULATOR_APK=pass sha256=[0-9a-f]{64} package=com\.carriez\.flutter_hbb abi=x86_64 native_libraries=[1-9][0-9]* signer=[0-9A-F]{64} signing=test-only$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android emulator APK receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_APK=' "$output")" -eq 1 ] \
        || fail 'Android emulator APK receipt is duplicated'
    test_receipt="$(grep -E \
        '^ANDROID_EMULATOR_INSTRUMENTATION_PACKAGE=pass sha256=[0-9a-f]{64} package=com\.carriez\.flutter_hbb\.test signer=[0-9A-F]{64} dex=present$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android instrumentation package receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_INSTRUMENTATION_PACKAGE=' "$output")" -eq 1 ] \
        || fail 'Android instrumentation package receipt is duplicated'
    renderer_receipt="$(grep -E \
        '^ANDROID_EMULATOR_RENDERER=pass requested=swiftshader observed=swiftshader angle=(present|absent) gles_sha256=[0-9a-f]{64}$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android renderer receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_RENDERER=' "$output")" -eq 1 ] \
        || fail 'Android renderer receipt is duplicated'
    smoke_receipt="$(grep -Fx \
        'ANDROID_EMULATOR_INSTRUMENTATION_SMOKE=pass target=com.carriez.flutter_hbb runner=ControlledCmStopInstrumentation process=main result=ok' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android instrumentation process smoke is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_INSTRUMENTATION_SMOKE=' "$output")" -eq 1 ] \
        || fail 'Android instrumentation process smoke is duplicated'
    runtime_receipt="$(grep -E \
        '^ANDROID_EMULATOR_APP=pass emulator=37\.1\.11 api=34 abi=x86_64 package=com\.carriez\.flutter_hbb activity=MainActivity launch_wait=(ok|timeout) state=resumed process=stable-five-seconds apk_sha256=[0-9a-f]{64} signing=test-only acceleration=kvm-nested gpu=swiftshader framebuffer=(480x800|800x480) selinux=Enforcing vm_network=none container_network=none cleanup=joined$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android emulator app runtime receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_APP=' "$output")" -eq 1 ] \
        || fail 'Android emulator app runtime receipt is duplicated'
    prepared_receipt="$(grep -E \
        '^ANDROID_EMULATOR_ARTIFACT_PREPARED=pass pending=\.android-x86_64-test-output-pending-[0-9a-f]{64} destination=android-x86_64-test apk_sha256=[0-9a-f]{64} test_sha256=[0-9a-f]{64} signing=test-only publication=atomic-no-clobber$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android emulator artifact preparation receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_ARTIFACT_PREPARED=' "$output")" -eq 1 ] \
        || fail 'Android emulator artifact preparation receipt is duplicated'
    check_receipt="$(grep -E \
        '^ANDROID_EMULATOR_APP_CHECK=pass apk_sha256=[0-9a-f]{64} artifact=prepared-test-only source=exact-archive target=x86_64-linux-android builder=sha256:[0-9a-f]{64} runtime=sha256:[0-9a-f]{64} vm_network=none container_network=none inputs=readonly cleanup=joined$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android emulator app-check receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_APP_CHECK=' "$output")" -eq 1 ] \
        || fail 'Android emulator app-check receipt is duplicated'
    [[ "$apk_receipt" =~ sha256=([0-9a-f]{64}) ]] \
        || fail 'Android emulator APK receipt digest is malformed'
    apk_sha256=${BASH_REMATCH[1]}
    [[ "$test_receipt" =~ sha256=([0-9a-f]{64}) ]] \
        || fail 'Android instrumentation package receipt digest is malformed'
    test_sha256=${BASH_REMATCH[1]}
    case "$runtime_receipt|$prepared_receipt|$check_receipt" in
        *"apk_sha256=$apk_sha256"*"apk_sha256=$apk_sha256"*"apk_sha256=$apk_sha256"*) ;;
        *) fail 'Android emulator app receipts do not identify one APK digest' ;;
    esac
    case "$prepared_receipt" in
        *"test_sha256=$test_sha256"*) ;;
        *) fail 'Android artifact preparation does not identify the installed test APK' ;;
    esac

    "$CLIENT" --host "unix://$SOCK" image rm "$ANDROID_BUILDER_CONFIG_ID" >/dev/null \
        || fail 'Android app builder image could not be retired'
    "$CLIENT" --host "unix://$SOCK" image rm "$DEV_CHECK_IMAGE_CONFIG_ID" >/dev/null \
        || fail 'Android app runtime image could not be retired'
    [ -z "$("$CLIENT" --host "unix://$SOCK" image ls -aq)" ] \
        || fail 'Android emulator app check left an image'

    [ "$source_before" = \
      "$source_archive_sha:$(sha256sum \
          "$source_root/scripts/pins.env" \
          "$source_root/scripts/android-emulator-app-check.sh" \
          "$source_root/scripts/android-apk-build.sh" \
          "$source_root/scripts/smoke-android-emulator-boot.sh" \
          "$source_root/scripts/verify-android-emulator-apk.py" \
          "$source_root/scripts/publish-artifact-result.py")" ] \
        || fail 'Android emulator app source inputs changed during execution'
    [ "$(sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | awk '{ print $1 }')" = \
      "$source_archive_sha" ] \
        || fail 'Android emulator app source archive changed during execution'
    [ "$(sha256sum "$source_copy" | awk '{ print $1 }')" = "$source_archive_sha" ] \
        || fail 'private Android emulator app source copy changed during execution'

    umount "$online_mount" \
        || fail 'cannot retire the Android emulator app input projection'
    ANDROID_EMULATOR_ONLINE_MOUNTED=0
    stop_docker_authority
    umount "$inputs" \
        || fail 'cannot retire the sealed Android emulator app input mount'
    SEALED_INPUTS_MOUNTED=0
    umount "$artifact_output" \
        || fail 'cannot retire the Android artifact output mount'
    ANDROID_ARTIFACT_OUTPUT_MOUNTED=0
    printf '%s\n' "$apk_receipt" "$test_receipt" "$renderer_receipt" \
        "$smoke_receipt" "$runtime_receipt" \
        "$prepared_receipt" "$check_receipt"
    grep -E '^ANDROID_BACKUP_APK_(CASE|CHECK)=|^ok Android APK manifest authority:' \
        "$output" || fail 'Android backup validation details are absent'
    printf 'ANDROID_EMULATOR_APP_VM=pass commit=%s tree=%s target=x86_64-linux-android emulator=%s api=%s builder_index=%s builder_runtime=%s runtime_index=%s runtime_config=%s apk_sha256=%s signing=test-only artifact=prepared-test-only output=writable-landlocked uid=1000 gid=1000 vm_network=none container_network=none inputs=readonly-landlocked source=exact-pushed cleanup=joined\n' \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$ANDROID_EMULATOR_SOURCE_TREE" \
        "$ANDROID_EMULATOR_VERSION" "$ANDROID_EMULATOR_SYSTEM_IMAGE_API" \
        "$ANDROID_BUILDER_IMAGE_ID" "$ANDROID_BUILDER_CONFIG_ID" \
        "$DEV_CHECK_IMAGE_ID" "$DEV_CHECK_IMAGE_CONFIG_ID" "$apk_sha256"
}

forward_android_runtime_progress() {
    local line
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in
            'ANDROID_PEER_ARTIFACT_ADMITTED=pass '*)
                printf 'ANDROID_RUNTIME_PROGRESS event=peer-admitted build=absent\n'
                ;;
            'X11_FRAME_SOURCE_BUILD=pass '*)
                printf 'ANDROID_RUNTIME_PROGRESS event=frame-source-built copies=2\n'
                ;;
            'ANDROID_RUNTIME_STAGE '*)
                printf 'ANDROID_RUNTIME_PROGRESS event=runtime-stage %s\n' \
                    "${line#ANDROID_RUNTIME_STAGE }"
                ;;
        esac
    done
}

prepare_android_peer_input_provider() {
    local source_root=$1 build=$ROOT/android-peer-input-provider-build
    local installed=$ROOT/android-peer-input-provider-installed
    local copy output metadata digest bytes source_sha
    [ ! -e "$build" ] && [ ! -L "$build" ] \
        && [ ! -e "$installed" ] && [ ! -L "$installed" ] \
        || fail 'Android peer input-provider preparation is already occupied'
    source_sha="$(cd "$source_root" && sha256sum \
        libs/libxdo-sys-stub/native/build.py libs/libxdo-sys-stub/native/xdo.c \
        libs/libxdo-sys-stub/native/xdo.h libs/libxdo-sys-stub/native/xdo_version.h \
        | sha256sum | awk '{print $1}')"
    install -d -o 1000 -g 1000 -m 0700 "$build"
    for copy in first second; do
        install -d -o 1000 -g 1000 -m 0700 "$build/$copy"
        CONTAINER_ID="$(flutter_peer_provider_docker create \
            --pull=never --network=none --read-only --user 1000:1000 \
            --cap-drop=ALL --security-opt=no-new-privileges \
            --security-opt=apparmor=docker-default --pids-limit=128 \
            --memory=512m --memory-swap=512m --cpus=2 --ulimit core=0:0 \
            --mount "type=bind,source=$source_root,target=/source,readonly,bind-recursive=disabled" \
            --mount "type=bind,source=$build/$copy,target=/provider-build,bind-recursive=disabled" \
            --tmpfs /tmp:rw,noexec,nosuid,nodev,size=64m,mode=700,uid=1000,gid=1000 \
            "$DEV_CHECK_IMAGE_CONFIG_ID" /usr/bin/python3 -I -S \
            /source/libs/libxdo-sys-stub/native/build.py --output /provider-build/libxdo.so.3)" \
            || fail 'cannot create the Android peer input-provider compiler'
        [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'input-provider compiler identity differs'
        metadata="$(flutter_peer_provider_docker inspect --format \
            '{{.Image}}|{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.Config.User}}|{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.CgroupnsMode}}|{{json .HostConfig.Devices}}|{{json .HostConfig.PortBindings}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}' "$CONTAINER_ID")"
        [ "$metadata" = "$DEV_CHECK_IMAGE_CONFIG_ID|none|true|1000:1000|false||private|private|[]|{}|[\"ALL\"]|[\"no-new-privileges\",\"apparmor=docker-default\"]" ] \
            || fail 'Android peer input-provider compiler authority differs'
        metadata="$(flutter_peer_provider_docker inspect --format \
            '{{range $i, $m := .Mounts}}{{if $i}}{{println}}{{end}}{{$m.Type}}|{{$m.Source}}|{{$m.Destination}}|{{$m.RW}}{{end}}' "$CONTAINER_ID" | LC_ALL=C sort)"
        [ "$metadata" = "$(printf '%s\n' "bind|$source_root|/source|false" \
            "bind|$build/$copy|/provider-build|true" | LC_ALL=C sort)" ] \
            || fail 'Android peer input-provider compiler mounts differ'
        output=$ROOT/android-peer-input-provider-$copy.out
        flutter_peer_provider_docker start --attach "$CONTAINER_ID" >"$output" 2>&1 \
            || { cat "$output" >&2; fail 'Android peer input-provider compilation failed'; }
        [ "$(flutter_peer_provider_docker inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
            || fail 'Android peer input-provider compiler did not join cleanly'
        flutter_peer_provider_docker rm "$CONTAINER_ID" >/dev/null
        CONTAINER_ID=
        [ -f "$build/$copy/libxdo.so.3" ] && [ ! -L "$build/$copy/libxdo.so.3" ] \
            && [ "$(stat -c '%u:%g:%a:%h' "$build/$copy/libxdo.so.3")" = 1000:1000:644:1 ] \
            || fail 'compiled Android peer input-provider metadata differs'
        bytes="$(stat -c '%s' "$build/$copy/libxdo.so.3")"
        [ "$bytes" -gt 0 ] && [ "$bytes" -le 1048576 ] || fail 'input-provider size differs'
        digest="$(sha256sum <"$build/$copy/libxdo.so.3" | awk '{print $1}')"
        [ "$(grep -Fxc "NATIVE_XDO_BUILD=pass sha256=$digest bytes=$bytes version=3.20160805.1-rustdesk24 source=checked-in" "$output")" -eq 1 ] \
            || fail 'Android peer input-provider build receipt differs'
        cat "$output"
    done
    cmp -s "$build/first/libxdo.so.3" "$build/second/libxdo.so.3" \
        || fail 'Android peer input-provider builds differ'
    install -d -o 0 -g 0 -m 0555 "$installed"
    install -o 0 -g 0 -m 0444 "$build/first/libxdo.so.3" "$installed/libxdo.so.3"
    [ "$(stat -c '%u:%g:%a:%h:%s' "$installed/libxdo.so.3")" = "0:0:444:1:$bytes" ] \
        && [ "$(sha256sum <"$installed/libxdo.so.3" | awk '{print $1}')" = "$digest" ] \
        || fail 'protected Android peer input-provider installation differs'
    printf 'ANDROID_PEER_INPUT_PROVIDER_PREPARED=pass sha256=%s bytes=%s source_commit=%s source_sha256=%s builds=2 equality=bytes root=disposable-guest-only\n' \
        "$digest" "$bytes" "$ANDROID_EMULATOR_SOURCE_COMMIT" "$source_sha"
}

run_android_emulator_runtime() {
    local inputs=/mnt/rustdesk-sealed-inputs
    local artifact_input=/mnt/rustdesk-android-artifact-input
    local peer_mount=/mnt/rustdesk-android-peer-artifact-input
    local peer_input=$peer_mount/linux-x86_64-peer
    local artifact_destination=$artifact_input/android-x86_64-test
    local apk=$artifact_destination/rustdesk-x86_64-runtime-test.apk
    local checksum=$apk.sha256
    local test_apk=$artifact_destination/rustdesk-x86_64-instrumentation-test.apk
    local test_checksum=$test_apk.sha256
    local staged_apk=$ROOT/android-emulator-runtime-artifact.apk
    local staged_test_apk=$ROOT/android-emulator-runtime-instrumentation.apk
    local source_root=$ROOT/android-emulator-runtime-source
    local online_mount=$source_root/online
    local output=$ROOT/android-emulator-runtime.out
    local emulator_archive=$inputs/candidates/android-emulator/emulator-linux_x64-${ANDROID_EMULATOR_ARCHIVE_BUILD}.zip
    local system_archive=$inputs/candidates/android-emulator/x86_64-${ANDROID_EMULATOR_SYSTEM_IMAGE_API}_r${ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE_REVISION}.zip
    local adb=$inputs/inputs/android-sdk/platform-tools/adb
    local builder_archive=$inputs/inputs/build-images/android-builder.docker.tar.gz
    local runtime_archive=$inputs/inputs/verifier-images/devcheck.docker.tar.gz
    local source_archive_sha input_mount_options artifact_mount_options online_mount_options
    local builder_load runtime_load workload_status=0 source_before inputs_before artifact_before
    local staged_apk_before
    local entry_receipt apk_receipt instrumentation_receipt renderer_receipt runtime_receipt peer_artifact_receipt frame_source_receipt input_provider_receipt
    local -a runtime_arguments=()
    local lifecycle_receipt task_park_receipt peer_receipt focused_recents_receipt check_receipt
    local resource_bound_receipt soak_receipt
    local checksum_line runtime_peer phase_ordinal phase ordinal
    local recents_build_receipt recents_driver_receipt recents_driver_sha256
    local recents_cycles recents_cycle_pattern recents_cycle recents_task_id
    local recents_task_ids
    local -a recents_action_receipts recents_outcome_receipts cycle_outcomes
    local -a presentation_stage_receipts resource_samples
    local frame_endpoint_receipt frame_parser_receipt
    local frame_observer_self_test_receipt frame_observer_build_receipt
    local frame_observer_receipt frame_observer_dependency_manifest_sha256
    local -a git_builder=(
        setpriv --reuid=1000 --regid=1000 --clear-groups
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C
        GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
        GIT_CONFIG_SYSTEM=/dev/null GIT_TERMINAL_PROMPT=0
        GIT_NO_REPLACE_OBJECTS=1
    )

    [[ "$ANDROID_EMULATOR_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Android emulator runtime harness commit is malformed'
    [[ "$ANDROID_EMULATOR_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Android emulator runtime harness tree is malformed'
    [[ "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android emulator runtime harness archive digest is malformed'
    [[ "$ANDROID_RUNTIME_ARTIFACT_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Android emulator runtime artifact commit is malformed'
    [[ "$ANDROID_RUNTIME_ARTIFACT_TREE" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'Android emulator runtime artifact tree is malformed'
    [[ "$ANDROID_RUNTIME_APK_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android emulator runtime APK digest is malformed'
    [[ "$ANDROID_RUNTIME_TEST_APK_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android emulator runtime instrumentation digest is malformed'
    case "$ANDROID_RUNTIME_SCENARIO" in
        recents|backup-transfer|peer-lifecycle|controlled-cm|storage-reload) ;;
        *) fail 'unknown Android emulator runtime scenario' ;;
    esac
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        [[ "$ANDROID_RUNTIME_PEER_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
            && [[ "$ANDROID_RUNTIME_PEER_TREE" =~ ^[0-9a-f]{40}$ ]] \
            && [[ "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256" =~ ^[0-9a-f]{64}$ ]] \
            || fail 'Android runtime peer artifact identity is malformed'
    fi
    [ -f "$ANDROID_EMULATOR_SOURCE_ARCHIVE" ] \
        && [ ! -L "$ANDROID_EMULATOR_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$ANDROID_EMULATOR_SOURCE_ARCHIVE")" = \
             4000:4000:400:1 ] \
        || fail 'Android emulator runtime harness archive metadata differs'
    source_archive_sha="$(sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_archive_sha" = "$ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'Android emulator runtime harness archive digest differs'

    rm -rf -- "$source_root"
    mkdir "$source_root"
    tar -xf "$ANDROID_EMULATOR_SOURCE_ARCHIVE" \
        --no-same-owner --no-same-permissions -C "$source_root" \
        || fail 'cannot extract the exact Android emulator runtime harness archive'
    [ -z "$(find "$source_root" -xdev \
        \( ! -type d -a ! -type f \) -print -quit)" ] \
        || fail 'Android emulator runtime harness archive contains a non-file entry'
    chown -R 1000:1000 "$source_root"
    "${git_builder[@]}" /usr/bin/git -c init.defaultBranch=master \
        -C "$source_root" init -q \
        || fail 'cannot initialize the Android emulator runtime harness index'
    "${git_builder[@]}" /usr/bin/git -C "$source_root" add -f -- . \
        || fail 'cannot index the exact Android emulator runtime harness'
    [ "$("${git_builder[@]}" /usr/bin/git -C "$source_root" write-tree)" = \
      "$ANDROID_EMULATOR_SOURCE_TREE" ] \
        || fail 'Android emulator runtime harness archive tree differs from the admitted commit'
    rm -rf -- "$source_root/.git"
    for workload in \
        android-emulator-runtime-check.sh \
        android-emulator-frame-observer.sh \
        android-emulator-frame.py \
        smoke-android-emulator-boot.sh \
        smoke-server-stage.sh \
        smoke-xvfb-prepare.sh \
        smoke-ready.sh \
        online-input-provenance.py \
        verify-android-emulator-apk.py \
        verify-android-apk-manifest.py \
        publish-artifact-result.py \
        offline-image-provenance.py \
        verify-vm-entry-preflight.sh; do
        [ -f "$source_root/scripts/$workload" ] \
            && [ ! -L "$source_root/scripts/$workload" ] \
            && [ "$(stat -c '%u:%g:%a:%h' -- \
                "$source_root/scripts/$workload")" = 1000:1000:700:1 ] \
            || fail "Android emulator runtime workload metadata differs: $workload"
    done
    for workload in pins.env lib.sh online-android-sdk-output.py \
        AndroidBackupControl.java build-android-backup-control.sh test-android-backup-transfer.py \
        android-storage-reload.sh android-storage-snapshot.py \
        build-x11-frame-source.py \
        android-peer-soak.py \
        android-peer-network.py android-peer-input.py flutter-peer-netem.py \
        android-peer-audio.py pa-runtime-fixture.sh verify-pa-runtime-candidate.py \
        android-peer-artifact.py \
        online-gradle-output.py \
        AndroidRecentsDismiss.java \
        AndroidEmulatorFrameObserver.java \
        android-emulator-frame-observer-dependencies.tsv \
        flutter-peer-source-x11.c \
        smoke-bind-loopback.c smoke-server-launcher.c \
        smoke-xvfb-files.tsv smoke-xvfb-packages.tsv; do
        [ -f "$source_root/scripts/$workload" ] \
            && [ ! -L "$source_root/scripts/$workload" ] \
            && [ "$(stat -c '%u:%g:%a:%h' -- \
                "$source_root/scripts/$workload")" = 1000:1000:600:1 ] \
            || fail "Android emulator runtime data-source metadata differs: $workload"
    done
    [ "$(sha256sum "$source_root/scripts/smoke-verifier-vm-authority-guest.sh" \
        | awk '{ print $1 }')" = \
      "$(sha256sum "${BASH_SOURCE[0]}" | awk '{ print $1 }')" ] \
        || fail 'Android emulator runtime source differs from its guest bootstrap'
    source_before="$source_archive_sha:$(sha256sum \
        "$source_root/scripts/pins.env" \
        "$source_root/scripts/lib.sh" \
        "$source_root/scripts/android-emulator-runtime-check.sh" \
        "$source_root/scripts/AndroidBackupControl.java" \
        "$source_root/scripts/build-android-backup-control.sh" \
        "$source_root/scripts/test-android-backup-transfer.py" \
        "$source_root/scripts/android-storage-reload.sh" \
        "$source_root/scripts/android-storage-snapshot.py" \
        "$source_root/scripts/android-peer-artifact.py" \
        "$source_root/scripts/publish-artifact-result.py" \
        "$source_root/scripts/AndroidRecentsDismiss.java" \
        "$source_root/scripts/android-emulator-frame-observer.sh" \
        "$source_root/scripts/android-emulator-frame.py" \
        "$source_root/scripts/android-peer-soak.py" \
        "$source_root/scripts/android-peer-network.py" \
        "$source_root/scripts/android-peer-input.py" \
        "$source_root/scripts/flutter-peer-netem.py" \
        "$source_root/scripts/android-peer-audio.py" \
        "$source_root/scripts/pa-runtime-fixture.sh" \
        "$source_root/scripts/verify-pa-runtime-candidate.py" \
        "$source_root/scripts/AndroidEmulatorFrameObserver.java" \
        "$source_root/scripts/android-emulator-frame-observer-dependencies.tsv" \
        "$source_root/scripts/smoke-android-emulator-boot.sh" \
        "$source_root/scripts/smoke-server-stage.sh" \
        "$source_root/scripts/smoke-xvfb-prepare.sh" \
        "$source_root/scripts/smoke-ready.sh" \
        "$source_root/scripts/online-input-provenance.py" \
        "$source_root/scripts/online-gradle-output.py" \
        "$source_root/scripts/flutter-peer-source-x11.c" \
        "$source_root/scripts/build-x11-frame-source.py" \
        "$source_root/scripts/smoke-bind-loopback.c" \
        "$source_root/scripts/smoke-server-launcher.c" \
        "$source_root/scripts/smoke-xvfb-files.tsv" \
        "$source_root/scripts/smoke-xvfb-packages.tsv" \
        "$source_root/scripts/verify-android-emulator-apk.py" \
        "$source_root/scripts/verify-android-apk-manifest.py" \
        "$source_root/scripts/online-android-sdk-output.py" \
        "$source_root/scripts/offline-image-provenance.py" \
        "$source_root/scripts/verify-vm-entry-preflight.sh")"
    frame_observer_dependency_manifest_sha256="$(sha256sum \
        "$source_root/scripts/android-emulator-frame-observer-dependencies.tsv" \
        | awk '{ print $1 }')" \
        || fail 'cannot digest the Android frame-observer dependency manifest'
    [[ "$frame_observer_dependency_manifest_sha256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'Android frame-observer dependency manifest digest is malformed'
    mkdir "$online_mount"
    chown 1000:1000 "$online_mount"
    chmod -R a-w -- "$source_root"

    mkdir "$inputs"
    mount -t virtiofs -o ro,nodev,nosuid rustdesk-sealed-inputs "$inputs" \
        || fail 'cannot mount the sealed Android runtime input authority'
    SEALED_INPUTS_MOUNTED=1
    input_mount_options="$(findmnt -n -o OPTIONS --target "$inputs")" \
        || fail 'sealed Android runtime input mount is absent'
    case ",$input_mount_options," in *,ro,*) ;; *) fail 'sealed Android runtime inputs are writable' ;; esac
    case ",$input_mount_options," in *,nodev,*) ;; *) fail 'sealed Android runtime inputs permit devices' ;; esac
    case ",$input_mount_options," in *,nosuid,*) ;; *) fail 'sealed Android runtime inputs permit set-user-ID execution' ;; esac
    case ",$input_mount_options," in
        *,noexec,*) fail 'sealed Android runtime inputs unexpectedly forbid authenticated tools' ;;
    esac

    mkdir "$artifact_input"
    mount -t virtiofs -o ro,nodev,nosuid,noexec \
        rustdesk-android-artifact-input "$artifact_input" \
        || fail 'cannot mount the commit-bound Android runtime artifact authority'
    ANDROID_ARTIFACT_INPUT_MOUNTED=1
    artifact_mount_options="$(findmnt -n -o OPTIONS --target "$artifact_input")" \
        || fail 'Android runtime artifact input mount is absent'
    case ",$artifact_mount_options," in *,ro,*) ;; *) fail 'Android runtime artifact input is writable' ;; esac
    case ",$artifact_mount_options," in *,nodev,*) ;; *) fail 'Android runtime artifact input permits devices' ;; esac
    case ",$artifact_mount_options," in *,nosuid,*) ;; *) fail 'Android runtime artifact input permits set-user-ID execution' ;; esac
    case ",$artifact_mount_options," in *,noexec,*) ;; *) fail 'Android runtime artifact input permits direct execution' ;; esac
    [ "$(stat -c '%u:%g:%a' -- "$artifact_input")" = 1000:1000:700 ] \
        && [ "$(find "$artifact_input" -mindepth 1 -maxdepth 1 -printf '%f\n')" = \
             android-x86_64-test ] \
        || fail 'commit-bound Android runtime artifact root differs'
    [ -d "$artifact_destination" ] && [ ! -L "$artifact_destination" ] \
        && [ "$(stat -c '%u:%g:%a' -- "$artifact_destination")" = \
             1000:1000:700 ] \
        && [ "$(find "$artifact_destination" -mindepth 1 -maxdepth 1 \
            -printf '%f\n' | LC_ALL=C sort)" = \
             $'rustdesk-x86_64-instrumentation-test.apk\nrustdesk-x86_64-instrumentation-test.apk.sha256\nrustdesk-x86_64-runtime-test.apk\nrustdesk-x86_64-runtime-test.apk.sha256' ] \
        || fail 'commit-bound Android runtime artifact inventory differs'
    for artifact_file in "$apk" "$checksum" "$test_apk" "$test_checksum"; do
        [ -f "$artifact_file" ] && [ ! -L "$artifact_file" ] \
            && [ "$(stat -c '%u:%g:%a:%h' -- "$artifact_file")" = \
                 1000:1000:400:1 ] \
            || fail "commit-bound Android runtime artifact metadata differs: $artifact_file"
    done
    checksum_line="$(<"$checksum")"
    [ "$checksum_line" = \
      "$ANDROID_RUNTIME_APK_SHA256  rustdesk-x86_64-runtime-test.apk" ] \
        && [ "$(sha256sum "$apk" | awk '{ print $1 }')" = \
             "$ANDROID_RUNTIME_APK_SHA256" ] \
        || fail 'commit-bound Android runtime artifact digest differs'
    [ "$(<"$test_checksum")" = \
      "$ANDROID_RUNTIME_TEST_APK_SHA256  rustdesk-x86_64-instrumentation-test.apk" ] \
        && [ "$(sha256sum "$test_apk" | awk '{ print $1 }')" = \
             "$ANDROID_RUNTIME_TEST_APK_SHA256" ] \
        || fail 'commit-bound Android instrumentation APK digest differs'
    artifact_before="$(stat -c '%d:%i:%u:%g:%a' -- \
        "$artifact_input" "$artifact_destination"):$(stat -c \
        '%d:%i:%u:%g:%a:%h:%s' -- "$apk" "$checksum" "$test_apk" "$test_checksum"):$(sha256sum \
        "$apk" "$checksum" "$test_apk" "$test_checksum")"
    runtime_arguments=("$staged_apk" "$ANDROID_RUNTIME_APK_SHA256" \
        "$staged_test_apk" "$ANDROID_RUNTIME_TEST_APK_SHA256" \
        "$ANDROID_RUNTIME_ARTIFACT_COMMIT" "$ANDROID_RUNTIME_SCENARIO")
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        mkdir "$peer_mount"
        mount -t virtiofs -o ro,nodev,nosuid,noexec \
            rustdesk-android-peer-artifact-input "$peer_mount" \
            || fail 'cannot mount the source-bound Android peer capsule'
        ANDROID_PEER_ARTIFACT_INPUT_MOUNTED=1
        artifact_mount_options="$(findmnt -n -o OPTIONS --target "$peer_mount")"
        for option in ro nodev nosuid noexec; do
            case ",$artifact_mount_options," in
                *,$option,*) ;;
                *) fail "Android peer capsule input lacks $option" ;;
            esac
        done
        [ "$(stat -c '%u:%g:%a' -- "$peer_mount")" = 1000:1000:700 ] \
            && [ "$(find "$peer_mount" -mindepth 1 -maxdepth 1 -printf '%f\n')" = linux-x86_64-peer ] \
            && [ "$(stat -c '%u:%g:%a' -- "$peer_input")" = 1000:1000:500 ] \
            || fail 'Android peer capsule mount metadata differs'
        runtime_arguments+=("$peer_input" "$ANDROID_RUNTIME_PEER_COMMIT" \
            "$ANDROID_RUNTIME_PEER_TREE" "$ANDROID_RUNTIME_PEER_MANIFEST_SHA256")
    fi
    [ -z "$ANDROID_RUNTIME_EXTENSION" ] || runtime_arguments+=("$ANDROID_RUNTIME_EXTENSION")
    [ ! -e "$staged_apk" ] && [ ! -L "$staged_apk" ] \
        || fail 'Android runtime execution-copy destination already exists'
    [ ! -e "$staged_test_apk" ] && [ ! -L "$staged_test_apk" ] \
        || fail 'Android runtime instrumentation-copy destination already exists'
    install -o 1000 -g 1000 -m 0400 -- "$apk" "$staged_apk" \
        || fail 'cannot stage the authenticated APK on the disposable guest disk'
    install -o 1000 -g 1000 -m 0400 -- "$test_apk" "$staged_test_apk" \
        || fail 'cannot stage the authenticated instrumentation APK on the disposable guest disk'
    [ -f "$staged_apk" ] && [ ! -L "$staged_apk" ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' -- "$staged_apk")" = \
             "1000:1000:400:1:$(stat -c '%s' -- "$apk")" ] \
        && [ "$(sha256sum "$staged_apk" | awk '{ print $1 }')" = \
             "$ANDROID_RUNTIME_APK_SHA256" ] \
        || fail 'Android runtime execution copy differs from the authenticated artifact'
    [ -f "$staged_test_apk" ] && [ ! -L "$staged_test_apk" ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' -- "$staged_test_apk")" = \
             "1000:1000:400:1:$(stat -c '%s' -- "$test_apk")" ] \
        && [ "$(sha256sum "$staged_test_apk" | awk '{ print $1 }')" = \
             "$ANDROID_RUNTIME_TEST_APK_SHA256" ] \
        || fail 'Android runtime instrumentation copy differs from the authenticated artifact'
    staged_apk_before="$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$staged_apk" "$staged_test_apk"):$(sha256sum "$staged_apk" "$staged_test_apk")"

    mount --bind "$inputs" "$online_mount" \
        || fail 'cannot project the sealed inputs into the Android runtime harness'
    ANDROID_EMULATOR_RUNTIME_ONLINE_MOUNTED=1
    mount -o remount,bind,ro,nodev,nosuid "$online_mount" \
        || fail 'cannot make the Android runtime input projection read-only'
    online_mount_options="$(findmnt -n -o OPTIONS --target "$online_mount")" \
        || fail 'Android runtime input projection is absent'
    case ",$online_mount_options," in *,ro,*) ;; *) fail 'Android runtime input projection is writable' ;; esac
    case ",$online_mount_options," in *,nodev,*) ;; *) fail 'Android runtime input projection permits devices' ;; esac
    case ",$online_mount_options," in *,nosuid,*) ;; *) fail 'Android runtime input projection permits set-user-ID execution' ;; esac
    case ",$online_mount_options," in
        *,noexec,*) fail 'Android runtime input projection unexpectedly forbids authenticated tools' ;;
    esac

    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$emulator_archive")" = \
      "1000:1000:400:1:$SIZE_ANDROID_EMULATOR_LINUX_X64" ] \
        && [ "$(sha256sum "$emulator_archive" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_EMULATOR_LINUX_X64" ] \
        || fail 'sealed Android emulator archive differs for runtime replay'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$system_archive")" = \
      "1000:1000:400:1:$SIZE_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64" ] \
        && [ "$(sha256sum "$system_archive" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64" ] \
        || fail 'sealed Android system-image archive differs for runtime replay'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$adb")" = \
      "1000:1000:555:1:$SIZE_ANDROID_PLATFORM_TOOLS_ADB_37_0_1" ] \
        && [ "$(sha256sum "$adb" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_PLATFORM_TOOLS_ADB_37_0_1" ] \
        || fail 'sealed Android adb executable differs for runtime replay'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$builder_archive")" = \
      "1000:1000:400:1:$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE" ] \
        && [ "$(sha256sum "$builder_archive" | awk '{ print $1 }')" = \
             "$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE" ] \
        || fail 'sealed Android-builder archive differs for runtime replay'
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$runtime_archive")" = \
      "1000:1000:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        && [ "$(sha256sum "$runtime_archive" | awk '{ print $1 }')" = \
             "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'sealed Android runtime image archive differs for runtime replay'
    inputs_before="$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
        "$emulator_archive" "$system_archive" "$adb" \
        "$builder_archive" "$runtime_archive"):$(sha256sum \
        "$emulator_archive" "$system_archive" "$adb" \
        "$builder_archive" "$runtime_archive")"

    builder_load="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
                --archive "$builder_archive" \
                --archive-sha "$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE" \
                --archive-size "$ANDROID_BUILDER_IMAGE_ARCHIVE_SIZE" \
                --role android-builder \
                --expected-id "$ANDROID_BUILDER_IMAGE_ID" \
                --base "ubuntu:24.04@${SHA256_BASEIMAGE_UBUNTU_2404}" \
                --dockerfile-sha "$SHA256_ANDROID_BUILDER_CERTIFICATION_DOCKERFILE" \
                --recipe-sha "$SHA256_ANDROID_BUILDER_DOCKERFILE" \
                --dpkg-sha "$SHA256_ANDROID_BUILDER_DPKG_MANIFEST" \
                --bootstrap-image-id "$ANDROID_BUILDER_BOOTSTRAP_IMAGE_ID" \
                --bootstrap-manifest-id "$ANDROID_BUILDER_BOOTSTRAP_MANIFEST_ID" \
                --source-date-epoch "$SOURCE_DATE_EPOCH_PIN" \
                --config-id "$ANDROID_BUILDER_CONFIG_ID" \
                --manifest-id "$ANDROID_BUILDER_MANIFEST_ID"
    )" || fail 'certified Android-builder image verification/load failed for runtime replay'
    [ "$builder_load" = "loaded and verified android-builder $ANDROID_BUILDER_IMAGE_ID" ] \
        || fail "Android-builder image receipt differs for runtime replay: $builder_load"
    runtime_load="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$OFFLINE_IMAGE_PROVENANCE" verify-load \
                --archive "$runtime_archive" \
                --archive-sha "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
                --archive-size "$SIZE_DEV_CHECK_IMAGE_ARCHIVE" \
                --role devcheck \
                --expected-id "$DEV_CHECK_IMAGE_ID" \
                --base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}" \
                --dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE" \
                --dpkg-sha "$SHA256_DEV_CHECK_DPKG_MANIFEST" \
                --cargo-sha "$SHA256_DEV_CHECK_CARGO" \
                --rustc-sha "$SHA256_DEV_CHECK_RUSTC" \
                --debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT" \
                --security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT" \
                --source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH" \
                --config-id "$DEV_CHECK_IMAGE_CONFIG_ID" \
                --manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID"
    )" || fail 'certified Android runtime image verification/load failed for runtime replay'
    [ "$runtime_load" = "loaded and verified devcheck $DEV_CHECK_IMAGE_ID" ] \
        || fail "Android runtime image receipt differs for runtime replay: $runtime_load"

    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
        prepare_android_peer_input_provider "$source_root"
    fi
    mount_android_runtime_failure_output
    local -a impairment_supervisor=()
    if [ "$ANDROID_RUNTIME_EXTENSION" = --network-impairment ] || [ "$ANDROID_RUNTIME_EXTENSION" = --network-congestion ] || [ "$ANDROID_RUNTIME_EXTENSION" = --input-recovery ]; then
        impairment_supervisor=(/usr/bin/python3 -I -S "$source_root/scripts/flutter-peer-netem.py"
            "$DEV_CHECK_IMAGE_CONFIG_ID" --android --)
    fi
    set +e
    "${impairment_supervisor[@]}" setpriv --reuid=1000 --regid=1000 --clear-groups \
        env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
        /bin/bash "$source_root/scripts/android-emulator-runtime-check.sh" \
        "${runtime_arguments[@]}" \
        2>&1 | tee "$output" | forward_android_runtime_progress
    workload_status=$?
    set -e
    if [ "$workload_status" -ne 0 ]; then
        grep '^ANDROID_PEER_ARTIFACT_ADMITTED=' "$output" >&2 || true
        if [ "$ANDROID_RUNTIME_EXTENSION" = --network-impairment ] || [ "$ANDROID_RUNTIME_EXTENSION" = --network-congestion ] || [ "$ANDROID_RUNTIME_EXTENSION" = --input-recovery ]; then
            grep -E '^FLUTTER_PEER_(TCP_|NETEM|PACKET_CALIBRATION|CONGESTION_CALIBRATION|BANDWIDTH_OBSERVED|INTERFACE)' "$output" >&2 || true
        fi
        awk '
            /^ANDROID_FRAMEWORK_DIAGNOSTIC_BEGIN$/ { in_diag = 1 }
            in_diag { print }
            /^ANDROID_FRAMEWORK_DIAGNOSTIC_END$/ { in_diag = 0 }
        ' "$output" >&2
        awk '
            /^ANDROID_PEER_FRAMEBUFFER_(PNG|RECORD)_BEGIN / { in_png = 1; next }
            in_png {
                if (/^ANDROID_PEER_FRAMEBUFFER_(PNG|RECORD)_END( |$)/) in_png = 0
                next
            }
            /^ANDROID_CONNECTION_DIAGNOSTIC_BEGIN$/ { in_diag = 1; next }
            in_diag {
                if (/^ANDROID_CONNECTION_DIAGNOSTIC_END$/) in_diag = 0
                next
            }
            { print }
        ' "$output" | tail -n 320 >&2
        awk '
            /^ANDROID_PEER_FRAMEBUFFER_(PNG|RECORD)_BEGIN / { in_png = 1 }
            in_png { print }
            /^ANDROID_PEER_FRAMEBUFFER_(PNG|RECORD)_END( |$)/ { in_png = 0 }
        ' "$output" >&2
        awk '
            /^ANDROID_CONNECTION_DIAGNOSTIC_BEGIN$/ {
                block = ""
                in_diag = 1
            }
            in_diag { block = block $0 ORS }
            /^ANDROID_CONNECTION_DIAGNOSTIC_END$/ && in_diag {
                last = block
                in_diag = 0
            }
            END { printf "%s", last }
        ' "$output" >&2
        awk '
            /^ANDROID_PASSWORD_SUBMIT_DIAGNOSTIC_BEGIN$/ {
                block = ""
                in_diag = 1
            }
            in_diag { block = block $0 ORS }
            /^ANDROID_PASSWORD_SUBMIT_DIAGNOSTIC_END$/ && in_diag {
                last = block
                in_diag = 0
            }
            END { printf "%s", last }
        ' "$output" >&2
        awk '
            /^ANDROID_RECENTS_(OPEN|GESTURE)_OUTPUT_BEGIN / {
                block = ""
                in_block = 1
            }
            in_block { block = block $0 ORS }
            /^ANDROID_RECENTS_(OPEN|GESTURE)_OUTPUT_END / && in_block {
                print block
                block = ""
                in_block = 0
            }
        ' "$output" >&2
        grep -E '^ANDROID_RECENTS_(OPEN_ACTION|DISMISS_ACTION|DISMISS_OUTCOME|TASK_DIAGNOSTIC|TASK_RECORD)=' \
            "$output" | tail -n 80 >&2 || true
        grep '^ANDROID_PERMANENT_PASSWORD_SUBMIT=' "$output" \
            | tail -n 20 >&2 || true
        grep '^ANDROID_PERMANENT_PASSWORD_ACTION=' "$output" \
            | tail -n 20 >&2 || true
        grep '^ANDROID_MAIN_SERVICE_LOG_' "$output" \
            | tail -n 40 >&2 || true
        grep -E '^ANDROID_PEER_(INITIAL_CREDENTIAL_PROMPT|PASSWORD_INPUT|PASSWORD_ACTION|PASSWORD_SUBMIT|CREDENTIAL_RECOVERY|CONNECTION_WAIT|CONNECTION_READY|CONNECTION_STATE)=' \
            "$output" | tail -n 80 >&2 || true
        grep '^ANDROID_PEER_PROCESS_THREAD ' "$output" \
            | tail -n 64 >&2 || true
        grep '^ANDROID_PEER_FRAME_SAMPLE ' "$output" | tail -n 120 >&2 || true
        grep '^ANDROID_PEER_FRAMEBUFFER_DIAGNOSTIC ' "$output" \
            | tail -n 20 >&2 || true
        grep -E '^(ANDROID_PEER_PRESENTATION_(STAGE|PROGRESS)|.*RUSTDESK_PRESENTATION_PROGRESS )' \
            "$output" | tail -n 160 >&2 || true
        grep '^Android initial UI:' "$output" | tail -n 80 >&2 || true
        grep '^Android emulator boot smoke:' "$output" | tail -n 20 >&2 || true
        fail "Android emulator runtime replay exited with status $workload_status"
    fi
    [ "$(stat -c '%s' -- "$output")" -le 2097152 ] \
        || fail 'Android emulator runtime replay output exceeds its bound'
    if [ "$ANDROID_RUNTIME_EXTENSION" = --input-latency ] || [ "$ANDROID_RUNTIME_EXTENSION" = --input-recovery ]; then
        [ "$(grep -Fxc 'ANDROID_PEER_INPUT=pass trials=120 bootstrap=1 pixels=actual input=android-framework-keyboard response_limit_ms=2000 quiet_min_ms=200 observer_limit_ms=500 connection=retained source=resumed' "$output")" -eq 1 ] \
            && [ "$(grep -c '^ANDROID_PEER_INPUT_CASE=' "$output")" -eq 121 ] \
            || fail 'Android input-to-visible evidence is incomplete'
        if [ "$ANDROID_RUNTIME_EXTENSION" = --input-recovery ]; then
            [ "$(grep -Fxc 'ANDROID_PEER_INPUT_RECOVERY=pass cycles=2 outage_seconds=2,6 recovered_trials=80 pixels=actual connection=retained recovery_limit_ms=8000 drift_limit_ms=250 transport=adb-reverse-linux-tcp-leg impairment=retired' "$output")" -eq 1 ] \
                && [ "$(grep -c '^ANDROID_PEER_INPUT_RECOVERED=' "$output")" -eq 80 ] \
                && [ "$(grep -c '^ANDROID_PEER_INPUT_RECOVERY_CASE=' "$output")" -eq 2 ] \
                && [ "$(grep -Fxc 'FLUTTER_PEER_NETEM_JOINED status=0 namespace=retired socket=removed' "$output")" -eq 1 ] \
                && [ "$(grep -c '^FLUTTER_PEER_TCP_OBSERVED=' "$output")" -eq 1 ] \
                || fail 'Android input recovery or impairment retirement is incomplete'
        fi
    fi
    if [ "$ANDROID_RUNTIME_EXTENSION" = --network-impairment ] || [ "$ANDROID_RUNTIME_EXTENSION" = --network-congestion ]; then
        local network_cycles=6
        [ "$ANDROID_RUNTIME_EXTENSION" != --network-congestion ] || network_cycles=3
        [ "$(grep -Fxc "ANDROID_PEER_NETWORK=pass cycles=$network_cycles pixels=actual connection=retained recovery_limit_ms=8000 drift_limit_ms=250 observer_limit_ms=500 transport=adb-reverse-linux-tcp-leg impairment=retired" "$output")" -eq 1 ] \
            && [ "$(grep -c '^ANDROID_PEER_NETWORK_CASE=' "$output")" -eq "$network_cycles" ] \
            && [ "$(grep -Fxc 'FLUTTER_PEER_NETEM_JOINED status=0 namespace=retired socket=removed' "$output")" -eq 1 ] \
            && [ "$(grep -c '^FLUTTER_PEER_TCP_OBSERVED=' "$output")" -eq 1 ] \
            || fail 'Android network recovery or impairment retirement is incomplete'
    fi
    if [ "$ANDROID_RUNTIME_EXTENSION" = --soak ]; then
        soak_receipt="$(grep -Fx 'ANDROID_PEER_SOAK=pass seconds=7200 observation=per-second age_limit_ms=2000 observer_limit_ms=500 gap_limit_ms=2000 drift_limit_ms=250 resources=rss-threads task=stable process=stable peer=stable logs=retained' "$output")" \
            || fail 'the requested uninterrupted Android soak did not complete'
        [ "$(grep -c '^ANDROID_PEER_SOAK=' "$output")" -eq 1 ] \
            || fail 'the uninterrupted Android soak receipt is duplicated'
    fi
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        peer_artifact_receipt="$(grep -Fx \
            "ANDROID_PEER_ARTIFACT_ADMITTED=pass commit=$ANDROID_RUNTIME_PEER_COMMIT tree=$ANDROID_RUNTIME_PEER_TREE manifest_sha256=$ANDROID_RUNTIME_PEER_MANIFEST_SHA256 builder=$DEV_CHECK_IMAGE_CONFIG_ID files=7 build=absent execution=readonly-guest-copy" \
            "$output")" || fail 'Android peer artifact admission receipt is absent'
        [ "$(grep -c '^ANDROID_PEER_ARTIFACT_ADMITTED=' "$output")" -eq 1 ] \
            || fail 'Android peer artifact admission receipt is duplicated'
    fi
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
        input_provider_receipt="$(grep -Fx \
            "ANDROID_PEER_INPUT_PROVIDER_OBSERVED=pass sha256=$(sha256sum <"$ROOT/android-peer-input-provider-installed/libxdo.so.3" | awk '{print $1}') unchanged=before-after mapping=owned-server cleanup=joined" \
            "$output")" || fail 'Android peer input-provider runtime observation differs'
        [ "$(grep -c '^ANDROID_PEER_INPUT_PROVIDER_OBSERVED=' "$output")" -eq 1 ] \
            || fail 'Android peer input-provider observation is duplicated'
        frame_source_receipt="$(grep -E \
            "^X11_FRAME_SOURCE_BUILD=pass source_sha256=$(sha256sum "$source_root/scripts/flutter-peer-source-x11.c" | awk '{ print $1 }') sha256=[0-9a-f]{64} bytes=[1-9][0-9]* copies=2 equality=byte-identical network=none output=private$" \
            "$output")" || fail 'independent Android display fixture build receipt differs'
        [ "$(grep -c '^X11_FRAME_SOURCE_BUILD=' "$output")" -eq 1 ] \
            || fail 'independent Android display fixture receipt is duplicated'
    fi
    entry_receipt="$(grep -Fx \
        "VERIFIER_VM_ENTRY_AUTHORITY=pass uid=1000 gid=1000 network=none docker=$EXPECTED_VERSION channel=guest-unix peer=pid-bound config=root-readonly daemon=vm-root" \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android runtime entry-authority receipt is absent'; }
    [ "$(grep -Fc 'VERIFIER_VM_ENTRY_AUTHORITY=' "$output")" -eq 1 ] \
        || fail 'Android runtime entry-authority receipt is duplicated'
    apk_receipt="$(grep -E \
        "^ANDROID_EMULATOR_APK=pass sha256=$ANDROID_RUNTIME_APK_SHA256 package=com\\.carriez\\.flutter_hbb abi=x86_64 native_libraries=[1-9][0-9]* signer=[0-9A-F]{64} signing=test-only$" \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android runtime APK receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_APK=' "$output")" -eq 1 ] \
        || fail 'Android runtime APK receipt is duplicated'
    instrumentation_receipt="$(grep -Fx \
        'ANDROID_EMULATOR_INSTRUMENTATION_SMOKE=pass target=com.carriez.flutter_hbb runner=ControlledCmStopInstrumentation process=main result=ok' \
        "$output")" \
        || fail 'Android runtime instrumentation execution receipt is absent'
    [ "$(grep -c '^ANDROID_EMULATOR_INSTRUMENTATION_SMOKE=' "$output")" -eq 1 ] \
        || fail 'Android runtime instrumentation execution receipt is duplicated'
    if [ "$ANDROID_RUNTIME_SCENARIO" != backup-transfer ] && [ "$ANDROID_RUNTIME_SCENARIO" != storage-reload ]; then
    recents_build_receipt="$(grep -E \
        '^ANDROID_RECENTS_GESTURE_BUILD=pass sha256=[0-9a-f]{64} source_sha256=[0-9a-f]{64} android_jar_sha256=[0-9a-f]{64} d8_sha256=[0-9a-f]{64} copies=2 equality=byte-identical network=none output=private-bind$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android Recents gesture-driver build receipt is absent'; }
    [ "$(grep -c '^ANDROID_RECENTS_GESTURE_BUILD=' "$output")" -eq 1 ] \
        || fail 'Android Recents gesture-driver build receipt is duplicated'
    [[ "$recents_build_receipt" =~ \
        sha256=([0-9a-f]{64})\ source_sha256= ]] \
        || fail 'Android Recents gesture-driver build receipt is malformed'
    recents_driver_sha256=${BASH_REMATCH[1]}
    recents_driver_receipt="$(grep -E \
        "^ANDROID_RECENTS_GESTURE_DRIVER=pass sha256=$recents_driver_sha256 framework=android14-ui-automation-direct open=ui-automation-app-switch-key-display-0 events=12 steps=10 step_ms=16 wait_for_animations=false runtime_uiautomator_sha256=[0-9a-f]{64} device_path=/data/local/tmp/rustdesk-recents-dismiss\.jar$" \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android Recents gesture-driver stage receipt is absent'; }
    [ "$(grep -c '^ANDROID_RECENTS_GESTURE_DRIVER=' "$output")" -eq 1 ] \
        || fail 'Android Recents gesture-driver stage receipt is duplicated'
    [[ "$recents_driver_receipt" =~ \
        runtime_uiautomator_sha256=([0-9a-f]{64})\ device_path= ]] \
        || fail 'Android Recents gesture-driver runtime UiAutomator digest is malformed'
    recents_runtime_uiautomator_sha256=${BASH_REMATCH[1]}
    case "$ANDROID_RUNTIME_SCENARIO" in
        recents)
            recents_cycles=10
            recents_cycle_pattern='([1-9]|10)'
            ;;
        peer-lifecycle)
            recents_cycles=6
            recents_cycle_pattern='[1-6]'
            ;;
        controlled-cm)
            recents_cycles=1
            recents_cycle_pattern=1
            ;;
        *)
            recents_cycles=2
            recents_cycle_pattern='[12]'
            ;;
    esac
    mapfile -t recents_open_action_receipts < <(grep -E \
        "^ANDROID_RECENTS_OPEN_ACTION=injected cycle=$recents_cycle_pattern task_id=[1-9][0-9]* mechanism=android14-ui-automation-app-switch-key keycode=187 events=2 display_id=0 source=keyboard device=virtual-keyboard wait_for_animations=false driver_elapsed_ms=[0-9]+ driver_sha256=$recents_driver_sha256$" \
        "$output" || true)
    [ "${#recents_open_action_receipts[@]}" -eq "$recents_cycles" ] \
        && [ "$(grep -c '^ANDROID_RECENTS_OPEN_ACTION=' "$output")" -eq \
             "$recents_cycles" ] \
        || { tail -n 320 "$output" >&2; fail 'Android Recents-open action receipts differ'; }
    for recents_open_action_receipt in "${recents_open_action_receipts[@]}"; do
        [[ "$recents_open_action_receipt" =~ \
            driver_elapsed_ms=([0-9]+)\ driver_sha256= ]] \
            || fail 'Android Recents-open driver elapsed time is malformed'
        recents_open_elapsed_ms=${BASH_REMATCH[1]}
        [ "$recents_open_elapsed_ms" -le 5000 ] \
            || fail 'Android Recents-open driver elapsed time is outside its bound'
    done
    mapfile -t recents_action_receipts < <(grep -E \
        "^ANDROID_RECENTS_DISMISS_ACTION=injected cycle=$recents_cycle_pattern task_id=[1-9][0-9]* bounds=[0-9]+,[0-9]+,[0-9]+,[0-9]+ start=[0-9]+,[0-9]+ end=[0-9]+,0 framework=android14-ui-automation-direct events=12 steps=10 step_ms=16 wait_for_animations=false driver_elapsed_ms=[0-9]+ driver_sha256=$recents_driver_sha256$" \
        "$output" || true)
    [ "${#recents_action_receipts[@]}" -eq "$recents_cycles" ] \
        && [ "$(grep -c '^ANDROID_RECENTS_DISMISS_ACTION=' "$output")" -eq \
             "$recents_cycles" ] \
        || { tail -n 320 "$output" >&2; fail 'Android Recents action receipts differ'; }
    recents_action_geometry_pattern='bounds=([0-9]+),([0-9]+),([0-9]+),([0-9]+) start=([0-9]+),([0-9]+) end=([0-9]+),0 '
    for recents_action_receipt in "${recents_action_receipts[@]}"; do
        [[ "$recents_action_receipt" =~ $recents_action_geometry_pattern ]] \
            || fail 'Android Recents action geometry is malformed'
        recents_left=${BASH_REMATCH[1]}
        recents_top=${BASH_REMATCH[2]}
        recents_right=${BASH_REMATCH[3]}
        recents_bottom=${BASH_REMATCH[4]}
        recents_start_x=${BASH_REMATCH[5]}
        recents_start_y=${BASH_REMATCH[6]}
        recents_end_x=${BASH_REMATCH[7]}
        [ "$recents_right" -gt "$recents_left" ] \
            && [ "$recents_bottom" -gt "$recents_top" ] \
            && [ "$recents_start_x" -eq \
                 "$(((recents_left + recents_right) / 2))" ] \
            && [ "$recents_start_y" -eq \
                 "$(((recents_top + recents_bottom) / 2))" ] \
            && [ "$recents_end_x" -eq "$recents_start_x" ] \
            || fail 'Android Recents action did not use the exact visible-task center'
        [[ "$recents_action_receipt" =~ \
            driver_elapsed_ms=([0-9]+)\ driver_sha256= ]] \
            || fail 'Android Recents driver elapsed time is malformed'
        recents_driver_elapsed_ms=${BASH_REMATCH[1]}
        [ "$recents_driver_elapsed_ms" -ge 160 ] \
            && [ "$recents_driver_elapsed_ms" -le 5000 ] \
            || fail 'Android Recents driver elapsed time is outside its bound'
    done
    mapfile -t recents_outcome_receipts < <(grep -E \
        "^ANDROID_RECENTS_DISMISS_OUTCOME=pass cycle=$recents_cycle_pattern task_id=[1-9][0-9]* actions=1$" \
        "$output" || true)
    [ "${#recents_outcome_receipts[@]}" -eq "$recents_cycles" ] \
        && [ "$(grep -c '^ANDROID_RECENTS_DISMISS_OUTCOME=' "$output")" -eq \
             "$recents_cycles" ] \
        || { tail -n 320 "$output" >&2; fail 'Android Recents outcome receipts differ'; }
    recents_task_ids=
    for recents_cycle in $(seq 1 "$recents_cycles"); do
        mapfile -t cycle_outcomes < <(printf '%s\n' \
            "${recents_outcome_receipts[@]}" | grep -E \
            "^ANDROID_RECENTS_DISMISS_OUTCOME=pass cycle=$recents_cycle task_id=[1-9][0-9]* actions=1$" || true)
        [ "${#cycle_outcomes[@]}" -eq 1 ] \
            || fail "Android Recents cycle $recents_cycle outcome differs"
        [[ "${cycle_outcomes[0]}" =~ task_id=([1-9][0-9]*)\ actions=1$ ]] \
            || fail "Android Recents cycle $recents_cycle task binding is malformed"
        recents_task_id=${BASH_REMATCH[1]}
        [ "$(printf '%s\n' "${recents_open_action_receipts[@]}" | grep -Ec \
            "^ANDROID_RECENTS_OPEN_ACTION=injected cycle=$recents_cycle task_id=$recents_task_id mechanism=android14-ui-automation-app-switch-key keycode=187 events=2 display_id=0 source=keyboard device=virtual-keyboard wait_for_animations=false driver_elapsed_ms=[0-9]+ driver_sha256=$recents_driver_sha256$" || true)" -eq 1 ] \
            || fail "Android Recents cycle $recents_cycle open/outcome binding differs"
        [ "$(printf '%s\n' "${recents_action_receipts[@]}" | grep -Ec \
            "^ANDROID_RECENTS_DISMISS_ACTION=injected cycle=$recents_cycle task_id=$recents_task_id .* driver_sha256=$recents_driver_sha256$" || true)" -eq 1 ] \
            || fail "Android Recents cycle $recents_cycle action/outcome binding differs"
        case " $recents_task_ids " in
            *" $recents_task_id "*)
                fail "Android Recents cycle $recents_cycle reused a task ID"
                ;;
        esac
        recents_task_ids="${recents_task_ids:+$recents_task_ids }$recents_task_id"
    done
    fi
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
    frame_endpoint_receipt="$(grep -Fx \
        'ANDROID_EMULATOR_FRAME_ENDPOINT=pass connect=127.0.0.1:8554 bind=[::]:8554 namespace=isolated-no-external-link transport=grpc-unary network=container-none' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android frame-endpoint receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_FRAME_ENDPOINT=' "$output")" -eq 1 ] \
        || fail 'Android frame-endpoint receipt is duplicated'
    frame_parser_receipt="$(grep -Fx \
        'ANDROID_EMULATOR_FRAME_PARSER_SELF_TEST=pass format=counter32 source=monotonic-publication alias=refused' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android frame-parser receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_FRAME_PARSER_SELF_TEST=' "$output")" -eq 1 ] \
        || fail 'Android frame-parser receipt is duplicated'
    frame_observer_self_test_receipt="$(grep -Fx \
        'ANDROID_EMULATOR_FRAME_OBSERVER_SELF_TEST=pass scenarios=10' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android frame-observer self-test receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_FRAME_OBSERVER_SELF_TEST=' "$output")" -eq 1 ] \
        || fail 'Android frame-observer self-test receipt is duplicated'
    frame_observer_build_receipt="$(grep -E \
        "^ANDROID_EMULATOR_FRAME_OBSERVER_BUILD=pass protoc=3\\.20\\.1 protobuf=3\\.22\\.3 grpc=1\\.57\\.0 jars=31 generated_sources=[1-9][0-9]* dependency_manifest_sha256=$frame_observer_dependency_manifest_sha256 network=container-loopback output=private-bind$" \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android frame-observer build receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_FRAME_OBSERVER_BUILD=' "$output")" -eq 1 ] \
        || fail 'Android frame-observer build receipt is duplicated'
    frame_observer_receipt="$(grep -E \
        '^ANDROID_EMULATOR_FRAME_OBSERVER=pass endpoint=127\.0\.0\.1:8554 transport=grpc-unary interval_ms=100 deadline_ms=250 format=rgb888 orientation=bottom-up frames_received=[1-9][0-9]* frames_published=[1-9][0-9]* last_seq=[0-9]+ cleanup=joined$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android frame-observer runtime receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_FRAME_OBSERVER=' "$output")" -eq 1 ] \
        || fail 'Android frame-observer runtime receipt is duplicated'
    fi
    renderer_receipt="$(grep -E \
        '^ANDROID_EMULATOR_RENDERER=pass requested=swiftshader observed=swiftshader angle=(present|absent) gles_sha256=[0-9a-f]{64}$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android renderer receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_RENDERER=' "$output")" -eq 1 ] \
        || fail 'Android renderer receipt is duplicated'
    runtime_receipt="$(grep -E \
        "^ANDROID_EMULATOR_APP=pass emulator=37\\.1\\.11 api=34 abi=x86_64 package=com\\.carriez\\.flutter_hbb activity=MainActivity launch_wait=(ok|timeout) state=resumed process=stable-five-seconds apk_sha256=$ANDROID_RUNTIME_APK_SHA256 signing=test-only acceleration=kvm-nested gpu=swiftshader framebuffer=(480x800|800x480) selinux=Enforcing vm_network=none container_network=none cleanup=joined$" \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android runtime app receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_APP=' "$output")" -eq 1 ] \
        || fail 'Android runtime app receipt is duplicated'
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
    lifecycle_receipt="$(grep -E \
        "^ANDROID_EMULATOR_LIFECYCLE=pass task_removals=6 task_result=removed service=foreground-preserved process=same-across-task-removal media_projection=ready-across-relaunch relaunch=resumed force_stop=process-and-service-stopped post_force_stop=new-process-service-stopped framework_anr=absent immersive_cling=(absent|dismissed-1) apk_sha256=$ANDROID_RUNTIME_APK_SHA256 vm_network=none container_network=none cleanup=joined$" \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android lifecycle runtime receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_LIFECYCLE=' "$output")" -eq 1 ] \
        || fail 'Android lifecycle runtime receipt is duplicated'
    task_park_receipt="$(grep -E \
        '^ANDROID_PEER_TASK_PARK=pass samples=6 interval_seconds=20 elapsed_ms=[1-9][0-9]* task=absent process=stable service=foreground-preserved keyed_sessions=unchanged peer_connections=0$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android removed-task hold receipt is absent'; }
    [ "$(grep -c '^ANDROID_PEER_TASK_PARK=' "$output")" -eq 1 ] \
        || fail 'Android removed-task hold receipt is duplicated'
    [[ "$task_park_receipt" =~ elapsed_ms=([1-9][0-9]*)\ task=absent ]] \
        && [ "${BASH_REMATCH[1]}" -ge 120000 ] \
        && [ "${BASH_REMATCH[1]}" -le 180000 ] \
        || fail 'Android removed-task hold duration is outside its bounded schedule'
    initial_credential_receipt="$(grep -E \
        '^ANDROID_PEER_INITIAL_CREDENTIAL_PROMPT=pass reason=missing-credential observer=(exact|android-accessibility-prefix-240) observed_network_attempts=0 pre_session_failure_delta=0 key_failure_delta=0 keyed_session_delta=0 established=0 prompt_ms=[0-9]+ prompt_limit_ms=240000$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android initial credential prompt receipt is absent'; }
    [ "$(grep -c '^ANDROID_PEER_INITIAL_CREDENTIAL_PROMPT=' "$output")" -eq 1 ] \
        || fail 'Android initial credential prompt receipt is malformed or duplicated'
    mapfile -t presentation_stage_receipts < <(grep -E \
        '^ANDROID_PEER_PRESENTATION_STAGE=pass phase=(initial|warm-reconnect-[1-6]|task-relaunch-[1-6]) ordinal=([1-9]|1[0-3]) server_connection=[1-9][0-9]* display=[0-9]+ server_wire_generation=[1-9][0-9]* viewer_wire_generation=[1-9][0-9]* server_wall_ms=[1-9][0-9]* server_queue_us=[0-9]+ viewer_mailbox_generation=[1-9][0-9]* viewer_wall_ms=[1-9][0-9]* receive_to_admit_us=[0-9]+ admit_to_dequeue_us=[0-9]+ decode_us=[0-9]+ dart_session=[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12} publication=[1-9][0-9]* dart_wall_ms=[1-9][0-9]* event_queue_us=[0-9]+ take_us=[0-9]+ checkpoint_us=[0-9]+ decode_commit_us=[0-9]+ ui_finalize_us=[0-9]+ dart_total_us=[0-9]+ image_conversions_active=[1-3] image_conversions_waiting=([0-9]|[1-5][0-9]|6[0-4]) image_conversions_peak=[1-3] client_owner=[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' \
        "$output" || true)
    [ "${#presentation_stage_receipts[@]}" -eq 13 ] \
        && [ "$(grep -c '^ANDROID_PEER_PRESENTATION_STAGE=' "$output")" -eq 13 ] \
        || { tail -n 320 "$output" >&2; fail 'Android presentation-stage receipts are absent, malformed, or duplicated'; }
    for phase_ordinal in 'initial 1' 'warm-reconnect-1 2' 'warm-reconnect-2 3' \
        'warm-reconnect-3 4' 'warm-reconnect-4 5' 'warm-reconnect-5 6' \
        'warm-reconnect-6 7' 'task-relaunch-1 8' 'task-relaunch-2 9' \
        'task-relaunch-3 10' 'task-relaunch-4 11' 'task-relaunch-5 12' \
        'task-relaunch-6 13'; do
        read -r phase ordinal <<<"$phase_ordinal"
        [ "$(printf '%s\n' "${presentation_stage_receipts[@]}" \
            | grep -Ec "^ANDROID_PEER_PRESENTATION_STAGE=pass phase=$phase ordinal=$ordinal ")" -eq 1 ] \
            || fail "Android presentation-stage binding differs for $phase"
    done
    mapfile -t resource_samples < <(grep -E \
        '^ANDROID_PEER_RESOURCE_SAMPLE=pass phase=(baseline|warm-reconnect-[1-6]|task-relaunch-[1-6]) ordinal=([0-9]|1[0-2]) rss_kib=[1-9][0-9]* threads=[1-9][0-9]* rss_growth_kib=[0-9]+ thread_growth=[0-9]+ handles=unobserved handle_reason=release-apk-nonroot-procfs-denied observer_survival=process-service-peer$' \
        "$output" || true)
    [ "${#resource_samples[@]}" -eq 13 ] \
        && [ "$(grep -c '^ANDROID_PEER_RESOURCE_SAMPLE=' "$output")" -eq 13 ] \
        || { tail -n 320 "$output" >&2; fail 'Android peer resource samples are absent, malformed, or duplicated'; }
    for phase_ordinal in 'baseline 0' 'warm-reconnect-1 1' 'warm-reconnect-2 2' \
        'warm-reconnect-3 3' 'warm-reconnect-4 4' 'warm-reconnect-5 5' \
        'warm-reconnect-6 6' 'task-relaunch-1 7' 'task-relaunch-2 8' \
        'task-relaunch-3 9' 'task-relaunch-4 10' 'task-relaunch-5 11' \
        'task-relaunch-6 12'; do
        read -r phase ordinal <<<"$phase_ordinal"
        [ "$(printf '%s\n' "${resource_samples[@]}" \
            | grep -Ec "^ANDROID_PEER_RESOURCE_SAMPLE=pass phase=$phase ordinal=$ordinal ")" -eq 1 ] \
            || fail "Android peer resource-sample binding differs for $phase"
    done
    resource_bound_receipt="$(grep -E \
        '^ANDROID_PEER_RESOURCE_BOUND=partial samples=13 replacement_samples=12 rss_baseline_kib=[1-9][0-9]* rss_max_kib=[1-9][0-9]* rss_final_kib=[1-9][0-9]* rss_growth_max_kib=[0-9]+ rss_growth_limit_kib=131072 threads_baseline=[1-9][0-9]* threads_max=[1-9][0-9]* threads_final=[1-9][0-9]* thread_growth_max=[0-9]+ thread_growth_limit=8 handles=unobserved handle_bound=open handle_reason=release-apk-nonroot-procfs-denied observer_survival=process-service-peer$' \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android peer aggregate resource bound is absent'; }
    [ "$(grep -c '^ANDROID_PEER_RESOURCE_BOUND=' "$output")" -eq 1 ] \
        || fail 'Android peer aggregate resource bound is duplicated'
    peer_receipt="$(grep -E \
        "^ANDROID_EMULATOR_PEER_LIFECYCLE=pass auth=cpace server=production address=127\\.0\\.0\\.1:22118 transport=adb-reverse-loopback service=foreground-preserved process=same-across-task-removal task_removals=6 old_sessions=closed replacements=6 warm_reconnects=6 warm_owner=preserved warm_recovery_max_ms=[0-9]+ initial_credential=missing-credential initial_credential_prompt_observer=(exact|android-accessibility-prefix-240) initial_credential_prompt_ms=[0-9]+ initial_credential_prompt_limit_ms=240000 initial_network_attempts=0 wrong_credential=peer-confirmation-unavailable-prompt wrong_attempts=1 auto_retry=absent credential_prompt_observer=(exact|android-accessibility-prefix-240) credential_prompt_ms=[0-9]+ credential_prompt_limit_ms=240000 auto_retry_observation_ms=140000 correct_credential_connection_ms=[0-9]+ credential_connection_limit_ms=240000 cached_connection_max_ms=[0-9]+ cached_connection_limit_ms=30000 initial_recovery_ms=[0-9]+ background_cycles=3 background_seconds=2,6,120 background_recovery_max_ms=[0-9]+ task_recovery_max_ms=[0-9]+ recovery_limit_ms=8000 freshness_max_ms=[0-9]+ freshness_limit_ms=2000 capture_max_ms=[0-9]+ capture_limit_ms=500 distinct_frames=(1[2-9]|[2-9][0-9]|[1-9][0-9]{2,}) resource_samples=13 resource_bound=partial-rss-threads handle_bound=open force_stop=baseline apk_sha256=$ANDROID_RUNTIME_APK_SHA256 vm_network=none container_network=none server_listener=127\\.0\\.0\\.1:21118 reverse_cleanup=removed x11=unix-only cleanup=joined$" \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android real-peer lifecycle receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_PEER_LIFECYCLE=' "$output")" -eq 1 ] \
        || fail 'Android real-peer lifecycle receipt is duplicated'
        runtime_peer=production-loopback-cpace-changing-display
    elif [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ]; then
        controlled_cm_receipt="$(grep -Fx \
            'ANDROID_CONTROLLED_CM_FILE=pass initiator=linux-probe responder=android-mainservice auth=cpace login=filetransfer cm=admitted directory=reply transport=adb-forward-loopback forward_cleanup=removed password_transport=stdin' \
            "$output")" || fail 'Android controlled-CM positive receipt is absent'
        controlled_stop_receipt="$(grep -Fx \
            'ANDROID_CONTROLLED_CM_STOP=pass command=production-ui-stop service=absent process=same live_keyed_cm=closed fresh_keyed_cm=refused forward_cleanup=removed force_stop=absent restart=keyed-cm-file-reply' \
            "$output")" || fail 'Android controlled-CM Stop receipt is absent'
        controlled_restart_receipt="$(grep -Fx \
            'ANDROID_CONTROLLED_CM_RESTART=pass auth=cpace login=filetransfer cm=admitted directory=reply service=foreground process=same forward_cleanup=removed force_stop=absent' \
            "$output")" || fail 'Android controlled-CM restart receipt is absent'
        controlled_lifecycle_receipt="$(grep -Fx \
            "ANDROID_EMULATOR_CONTROLLED_CM=pass task_removals=1 service=foreground-across-task-relaunch-then-stopped process=same positive=filetransfer-dir-reply stopped=live-keyed-cm-closed-and-fresh-refused restart=filetransfer-dir-reply framework_anr=absent apk_sha256=$ANDROID_RUNTIME_APK_SHA256 vm_network=none container_network=none cleanup=joined" \
            "$output")" || fail 'Android controlled-CM lifecycle receipt is absent'
        for marker in ANDROID_CONTROLLED_CM_FILE ANDROID_CONTROLLED_CM_STOP ANDROID_CONTROLLED_CM_RESTART ANDROID_EMULATOR_CONTROLLED_CM; do
            [ "$(grep -c "^$marker=" "$output")" -eq 1 ] \
                || fail "Android controlled-CM receipt is duplicated: $marker"
        done
        runtime_peer=production-loopback-cpace-controlled-cm
    elif [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        [ "$(grep -Fxc "ANDROID_STORAGE_RELOAD=pass generations=2 auth=before-after envelope=unchanged credential=unchanged restart=force-stop-and-ui-start observer=retired apk_sha256=$ANDROID_RUNTIME_APK_SHA256" "$output")" -eq 1 ] \
            && [ "$(grep -c '^ANDROID_STORAGE_RELOAD=' "$output")" -eq 1 ] \
            || fail 'Android encrypted-storage reload receipt differs'
        runtime_peer=production-loopback-cpace-storage-reload
    elif [ "$ANDROID_RUNTIME_SCENARIO" = backup-transfer ]; then
        [ "$(grep -Fxc "ANDROID_BACKUP_NATIVE=pass domains=9 control=transferred-restored app=preflight-rejected-no-archive restore=control-only cloud=refused selinux=Enforcing apk_sha256=$ANDROID_RUNTIME_APK_SHA256 cleanup=fixtures-removed" "$output")" -eq 1 ] \
            && [ "$(grep -c '^ANDROID_BACKUP_NATIVE=' "$output")" -eq 1 ] \
            || fail 'native Android backup acceptance receipt differs'
        runtime_peer=absent
    else
        focused_recents_receipt="$(grep -E \
            "^ANDROID_EMULATOR_RECENTS=pass task_removals=10 actions=10 open_actions=10 task_ids=distinct open=ui-automation-app-switch-key-display-0 driver=android14-ui-automation-direct events=12 steps=10 step_ms=16 wait_for_animations=false runtime_uiautomator_sha256=$recents_runtime_uiautomator_sha256 driver_sha256=$recents_driver_sha256 framework_anr=absent service=never-started relaunch=resumed apk_sha256=$ANDROID_RUNTIME_APK_SHA256 vm_network=none container_network=none cleanup=joined$" \
            "$output")" \
            || { tail -n 320 "$output" >&2; fail 'focused Android Recents runtime receipt is absent'; }
        [ "$(grep -c '^ANDROID_EMULATOR_RECENTS=' "$output")" -eq 1 ] \
            || fail 'focused Android Recents runtime receipt is duplicated'
        runtime_peer=absent
    fi
    check_receipt="$(grep -Fx \
        "ANDROID_EMULATOR_RUNTIME_CHECK=pass scenario=$ANDROID_RUNTIME_SCENARIO artifact_commit=$ANDROID_RUNTIME_ARTIFACT_COMMIT apk_sha256=$ANDROID_RUNTIME_APK_SHA256 test_sha256=$ANDROID_RUNTIME_TEST_APK_SHA256 signing=test-only package=com.carriez.flutter_hbb abi=x86_64 source=commit-bound-retained-artifact builder=$ANDROID_BUILDER_CONFIG_ID runtime=$DEV_CHECK_IMAGE_CONFIG_ID peer=$runtime_peer vm_network=none container_network=none inputs=readonly cleanup=joined" \
        "$output")" \
        || { tail -n 320 "$output" >&2; fail 'Android emulator runtime-check receipt is absent'; }
    [ "$(grep -c '^ANDROID_EMULATOR_RUNTIME_CHECK=' "$output")" -eq 1 ] \
        || fail 'Android emulator runtime-check receipt is duplicated'

    "$CLIENT" --host "unix://$SOCK" image rm "$ANDROID_BUILDER_CONFIG_ID" >/dev/null \
        || fail 'Android runtime verifier image could not be retired'
    "$CLIENT" --host "unix://$SOCK" image rm "$DEV_CHECK_IMAGE_CONFIG_ID" >/dev/null \
        || fail 'Android emulator runtime image could not be retired'
    [ -z "$("$CLIENT" --host "unix://$SOCK" image ls -aq)" ] \
        || fail 'Android emulator runtime replay left an image'
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        || fail 'Android emulator runtime replay left a container'

    [ "$source_before" = \
      "$source_archive_sha:$(sha256sum \
          "$source_root/scripts/pins.env" \
          "$source_root/scripts/lib.sh" \
          "$source_root/scripts/android-emulator-runtime-check.sh" \
          "$source_root/scripts/AndroidBackupControl.java" \
          "$source_root/scripts/build-android-backup-control.sh" \
          "$source_root/scripts/test-android-backup-transfer.py" \
          "$source_root/scripts/android-storage-reload.sh" \
          "$source_root/scripts/android-storage-snapshot.py" \
          "$source_root/scripts/android-peer-artifact.py" \
          "$source_root/scripts/publish-artifact-result.py" \
          "$source_root/scripts/AndroidRecentsDismiss.java" \
          "$source_root/scripts/android-emulator-frame-observer.sh" \
          "$source_root/scripts/android-emulator-frame.py" \
          "$source_root/scripts/android-peer-soak.py" \
          "$source_root/scripts/android-peer-network.py" \
          "$source_root/scripts/android-peer-input.py" \
          "$source_root/scripts/flutter-peer-netem.py" \
          "$source_root/scripts/android-peer-audio.py" \
          "$source_root/scripts/pa-runtime-fixture.sh" \
          "$source_root/scripts/verify-pa-runtime-candidate.py" \
          "$source_root/scripts/AndroidEmulatorFrameObserver.java" \
          "$source_root/scripts/android-emulator-frame-observer-dependencies.tsv" \
          "$source_root/scripts/smoke-android-emulator-boot.sh" \
          "$source_root/scripts/smoke-server-stage.sh" \
          "$source_root/scripts/smoke-xvfb-prepare.sh" \
          "$source_root/scripts/smoke-ready.sh" \
          "$source_root/scripts/online-input-provenance.py" \
          "$source_root/scripts/online-gradle-output.py" \
          "$source_root/scripts/flutter-peer-source-x11.c" \
          "$source_root/scripts/build-x11-frame-source.py" \
          "$source_root/scripts/smoke-bind-loopback.c" \
          "$source_root/scripts/smoke-server-launcher.c" \
          "$source_root/scripts/smoke-xvfb-files.tsv" \
          "$source_root/scripts/smoke-xvfb-packages.tsv" \
          "$source_root/scripts/verify-android-emulator-apk.py" \
          "$source_root/scripts/verify-android-apk-manifest.py" \
          "$source_root/scripts/online-android-sdk-output.py" \
          "$source_root/scripts/offline-image-provenance.py" \
          "$source_root/scripts/verify-vm-entry-preflight.sh")" ] \
        || fail 'Android emulator runtime harness inputs changed during execution'
    [ "$(sha256sum "$ANDROID_EMULATOR_SOURCE_ARCHIVE" | awk '{ print $1 }')" = \
      "$source_archive_sha" ] \
        || fail 'Android emulator runtime harness archive changed during execution'
    [ "$inputs_before" = \
      "$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
          "$emulator_archive" "$system_archive" "$adb" \
          "$builder_archive" "$runtime_archive"):$(sha256sum \
          "$emulator_archive" "$system_archive" "$adb" \
          "$builder_archive" "$runtime_archive")" ] \
        || fail 'sealed Android runtime inputs changed during execution'
    [ "$artifact_before" = \
      "$(stat -c '%d:%i:%u:%g:%a' -- \
          "$artifact_input" "$artifact_destination"):$(stat -c \
          '%d:%i:%u:%g:%a:%h:%s' -- "$apk" "$checksum" "$test_apk" "$test_checksum"):$(sha256sum \
          "$apk" "$checksum" "$test_apk" "$test_checksum")" ] \
        || fail 'commit-bound Android runtime artifact changed during execution'
    [ "$staged_apk_before" = \
      "$(stat -c '%d:%i:%u:%g:%a:%h:%s' -- \
          "$staged_apk" "$staged_test_apk"):$(sha256sum "$staged_apk" "$staged_test_apk")" ] \
        || fail 'Android runtime execution pair changed during execution'
    rm -- "$staged_apk" "$staged_test_apk" \
        || fail 'cannot retire the Android runtime execution pair'
    [ ! -e "$staged_apk" ] && [ ! -L "$staged_apk" ] \
        && [ ! -e "$staged_test_apk" ] && [ ! -L "$staged_test_apk" ] \
        || fail 'Android runtime execution pair survived retirement'

    umount "$online_mount" \
        || fail 'cannot retire the Android runtime input projection'
    ANDROID_EMULATOR_RUNTIME_ONLINE_MOUNTED=0
    stop_docker_authority
    umount "$artifact_input" \
        || fail 'cannot retire the commit-bound Android runtime artifact mount'
    ANDROID_ARTIFACT_INPUT_MOUNTED=0
    umount /mnt/rustdesk-android-runtime-failure || fail 'cannot retire the Android failure-output mount'
    ANDROID_RUNTIME_FAILURE_MOUNTED=0
    if [ "$ANDROID_PEER_ARTIFACT_INPUT_MOUNTED" -eq 1 ]; then
        umount "$peer_mount" || fail 'cannot retire the Android peer capsule mount'
        ANDROID_PEER_ARTIFACT_INPUT_MOUNTED=0
    fi
    umount "$inputs" \
        || fail 'cannot retire the sealed Android runtime input mount'
    SEALED_INPUTS_MOUNTED=0
    printf '%s\n' "$entry_receipt" "$apk_receipt" "$instrumentation_receipt" \
        "$renderer_receipt" "$runtime_receipt"
    if [ "$ANDROID_RUNTIME_SCENARIO" = backup-transfer ]; then
        grep '^ANDROID_BACKUP_' "$output"
    elif [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        grep '^ANDROID_STORAGE_' "$output"
    else
    printf '%s\n' "$recents_build_receipt" "$recents_driver_receipt" \
        "${recents_open_action_receipts[@]}" \
        "${recents_action_receipts[@]}" "${recents_outcome_receipts[@]}"
    fi
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ] \
       || [ "$ANDROID_RUNTIME_SCENARIO" = storage-reload ]; then
        printf '%s\n' "$peer_artifact_receipt"
    fi
    if [ "$ANDROID_RUNTIME_SCENARIO" = peer-lifecycle ]; then
        printf '%s\n' "$frame_source_receipt"
        printf '%s\n' "$frame_endpoint_receipt" "$frame_parser_receipt" \
            "$frame_observer_self_test_receipt" "$frame_observer_build_receipt" \
            "$frame_observer_receipt" "$lifecycle_receipt" "$task_park_receipt" \
            "$initial_credential_receipt" \
            "${presentation_stage_receipts[@]}" \
            "${resource_samples[@]}" "$resource_bound_receipt" \
            "$peer_receipt"
        grep -E '^ANDROID_PEER_SERVER_LOG_(DIAGNOSTIC=|TAIL )' "$output"
        grep -E '^ANDROID_PEER_AUDIO(_CAPTURE|_EMPTY)?=' "$output"
        grep -E '^ANDROID_PEER_STATIC_(CASE=|COMPLETE )' "$output"
        if [ "$ANDROID_RUNTIME_EXTENSION" = --input-latency ] || [ "$ANDROID_RUNTIME_EXTENSION" = --input-recovery ]; then
            grep -E '^ANDROID_PEER_INPUT(_[A-Z_]+)?=' "$output"
        else
            printf '%s\n' "$input_provider_receipt"
        fi
        if [ "$ANDROID_RUNTIME_EXTENSION" = --network-impairment ] || [ "$ANDROID_RUNTIME_EXTENSION" = --network-congestion ] || [ "$ANDROID_RUNTIME_EXTENSION" = --input-recovery ]; then
            grep -E '^(ANDROID_PEER_NETWORK(_[A-Z]+)?=|FLUTTER_PEER_(TCP_|NETEM|PACKET_CALIBRATION|CONGESTION_CALIBRATION|BANDWIDTH_OBSERVED|INTERFACE))' "$output"
        fi
        [ "$ANDROID_RUNTIME_EXTENSION" != --soak ] || printf '%s\n' "$soak_receipt"
    elif [ "$ANDROID_RUNTIME_SCENARIO" = controlled-cm ]; then
        printf '%s\n' "$controlled_cm_receipt" "$controlled_stop_receipt" \
            "$controlled_lifecycle_receipt"
    elif [ "$ANDROID_RUNTIME_SCENARIO" = recents ]; then
        printf '%s\n' "$focused_recents_receipt"
    fi
    printf '%s\n' "$check_receipt"
    printf 'ANDROID_EMULATOR_RUNTIME_VM=pass scenario=%s harness_commit=%s harness_tree=%s artifact_commit=%s artifact_tree=%s apk_sha256=%s test_sha256=%s target=x86_64-linux-android emulator=%s api=%s builder_index=%s builder_runtime=%s runtime_index=%s runtime_config=%s signing=test-only peer=%s uid=1000 gid=1000 vm_network=none container_network=none inputs=readonly-landlocked artifact=readonly-landlocked source=exact-pushed cleanup=joined\n' \
        "$ANDROID_RUNTIME_SCENARIO" \
        "$ANDROID_EMULATOR_SOURCE_COMMIT" "$ANDROID_EMULATOR_SOURCE_TREE" \
        "$ANDROID_RUNTIME_ARTIFACT_COMMIT" "$ANDROID_RUNTIME_ARTIFACT_TREE" \
        "$ANDROID_RUNTIME_APK_SHA256" "$ANDROID_RUNTIME_TEST_APK_SHA256" "$ANDROID_EMULATOR_VERSION" \
        "$ANDROID_EMULATOR_SYSTEM_IMAGE_API" "$ANDROID_BUILDER_IMAGE_ID" \
        "$ANDROID_BUILDER_CONFIG_ID" "$DEV_CHECK_IMAGE_ID" \
        "$DEV_CHECK_IMAGE_CONFIG_ID" "$runtime_peer"
}

run_flutter_model_tests() {
    local sealed_root=/mnt/rustdesk-sealed-inputs
    local inputs=$sealed_root
    local source_root=$ROOT/flutter-model-source
    local work_root=$ROOT/flutter-model-work
    local output=$ROOT/flutter-model-tests.out
    local result_validator=$ROOT/flutter-model-result-validator.py
    local model_count_file=$ROOT/flutter-model-test-count.txt model_test_count
    local pub_validator=$ROOT/flutter-pub-cache-validator.py
    local cargo_validator=$ROOT/flutter-cargo-vendor-validator.py
    local rust_archive=$inputs/rust-1.75.tar.xz
    local flutter_archive=$inputs/flutter-$FLUTTER_VERSION.tar.xz
    local llvm_archive=$inputs/llvm-15.0.6.tar.xz
    local cargo_vendor=$inputs/cargo-vendor
    local cargo_config=$inputs/cargo-vendor-config.toml
    local frb_codegen=$inputs/frb-tool/bin/flutter_rust_bridge_codegen
    local pub_cache=$inputs/pub-cache
    local builder_archive=$inputs/build-images/deb-builder.docker.tar.gz
    local load_output container_status=0 inspect namespace_inspect result_line
    local source_archive_sha input_mount_options cargo_receipt pub_receipt post_pub_receipt
    local tools_freshness_line source_authority source_writable=true
    local memory=8g memory_bytes=8589934592 result_prefix=FLUTTER_MODEL_TEST_JSON
    local -a toolchain_mounts=()
    local bridge_required=0
    if [[ "$FLUTTER_TEST_PROFILE" = models || "$FLUTTER_TEST_PROFILE" = connect-password || "$FLUTTER_TEST_PROFILE" = credential-dialog || "$FLUTTER_TEST_PROFILE" = terminal-output || "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = cm-duration || "$FLUTTER_TEST_PROFILE" = desktop-theme || "$FLUTTER_TEST_PROFILE" = peer-data || "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = file-search || "$FLUTTER_TEST_PROFILE" = file-columns || "$FLUTTER_TEST_PROFILE" = screenshot-save || "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes || "$FLUTTER_TEST_PROFILE" = floating-position || "$FLUTTER_TEST_PROFILE" = virtual-joystick || "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons || "$FLUTTER_TEST_PROFILE" = restart-dialog || "$FLUTTER_TEST_PROFILE" = custom-scale || "$FLUTTER_TEST_PROFILE" = trackpad-speed || "$FLUTTER_TEST_PROFILE" = audio-input || "$FLUTTER_TEST_PROFILE" = reconnect || "$FLUTTER_TEST_PROFILE" = connection-page || "$FLUTTER_TEST_PROFILE" = status-refresh || "$FLUTTER_TEST_PROFILE" = credential-badge || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = tab-selection || "$FLUTTER_TEST_PROFILE" = file-navigation || "$FLUTTER_TEST_PROFILE" = directory-ordering || "$FLUTTER_TEST_PROFILE" = modifier-release || "$FLUTTER_TEST_PROFILE" = auto-disconnect || "$FLUTTER_TEST_PROFILE" = combo-box || "$FLUTTER_TEST_PROFILE" = image-quality ]]; then
        bridge_required=1
        toolchain_mounts=(
            --mount "type=bind,source=$cargo_vendor,target=/online/cargo-vendor,readonly"
            --mount "type=bind,source=$rust_archive,target=/inputs/rust.tar.xz,readonly"
            --mount "type=bind,source=$llvm_archive,target=/inputs/llvm.tar.xz,readonly"
            --mount "type=bind,source=$cargo_config,target=/inputs/cargo-vendor-config.toml,readonly"
            --mount "type=bind,source=$frb_codegen,target=/inputs/flutter_rust_bridge_codegen,readonly"
        )
    fi
    local expected_result queue_sha256 tests_sha256 address_sha256 vectors_sha256
    local source_mount="type=bind,source=$source_root,target=/source"
    if [ "$FLUTTER_TEST_PROFILE" != models ]; then
        memory=2g
        memory_bytes=2147483648
        if [ "$FLUTTER_TEST_PROFILE" = frame-queue ]; then
            result_prefix=FLUTTER_FRAME_QUEUE_TEST_JSON
            expected_result='suites=1 tests=26'
        elif [ "$FLUTTER_TEST_PROFILE" = file-metadata ]; then
            result_prefix=FLUTTER_FILE_METADATA_TEST_JSON
            expected_result='suites=1 tests=16'
        elif [ "$FLUTTER_TEST_PROFILE" = hold-drag ]; then
            result_prefix=FLUTTER_HOLD_DRAG_TEST_JSON
            expected_result='suites=1 tests=17'
        elif [ "$FLUTTER_TEST_PROFILE" = locales ]; then
            memory=1280m
            memory_bytes=1342177280
            result_prefix=FLUTTER_LOCALE_TEST_JSON
            expected_result='suites=1 tests=16'
        elif [ "$FLUTTER_TEST_PROFILE" = path-labels ]; then
            result_prefix=FLUTTER_PATH_LABEL_TEST_JSON
            expected_result='suites=1 tests=16'
        elif [ "$FLUTTER_TEST_PROFILE" = setting-checkbox ]; then
            result_prefix=FLUTTER_SETTING_CHECKBOX_TEST_JSON
            expected_result='suites=1 tests=8'
        elif [ "$FLUTTER_TEST_PROFILE" = help-button ]; then
            memory=1280m
            memory_bytes=1342177280
            result_prefix=FLUTTER_HELP_BUTTON_TEST_JSON
            expected_result='suites=2 tests=14'
        elif [ "$FLUTTER_TEST_PROFILE" = menu-button ]; then
            memory=1280m
            memory_bytes=1342177280
            result_prefix=FLUTTER_MENU_BUTTON_TEST_JSON
            expected_result='suites=6 tests=61'
        elif [ "$FLUTTER_TEST_PROFILE" = keyboard-layout ]; then
            result_prefix=FLUTTER_KEYBOARD_LAYOUT_TEST_JSON
            expected_result='suites=1 tests=7'
        elif [ "$FLUTTER_TEST_PROFILE" = draggable-divider ]; then
            memory=1280m
            memory_bytes=1342177280
            result_prefix=FLUTTER_DRAGGABLE_DIVIDER_TEST_JSON
            expected_result='suites=1 tests=22'
        elif [ "$FLUTTER_TEST_PROFILE" = list-search ]; then
            result_prefix=FLUTTER_LIST_SEARCH_TEST_JSON
            expected_result='suites=1 tests=11'
        elif [ "$FLUTTER_TEST_PROFILE" = credential-badge ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_CREDENTIAL_BADGE_TEST_JSON
            expected_result='suites=2 tests=14'
        elif [ "$FLUTTER_TEST_PROFILE" = peer-search ]; then
            memory=1792m
            memory_bytes=1879048192
            result_prefix=FLUTTER_PEER_SEARCH_TEST_JSON
            expected_result='suites=1 tests=36'
        elif [ "$FLUTTER_TEST_PROFILE" = tab-selection ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_TAB_SELECTION_TEST_JSON
            expected_result='suites=2 tests=31'
        elif [ "$FLUTTER_TEST_PROFILE" = connection-page ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_CONNECTION_PAGE_TEST_JSON
            expected_result='suites=2 tests=18'
        elif [ "$FLUTTER_TEST_PROFILE" = status-refresh ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_STATUS_REFRESH_TEST_JSON
            expected_result='suites=2 tests=23'
        elif [ "$FLUTTER_TEST_PROFILE" = share-rdp ]; then
            result_prefix=FLUTTER_SHARE_RDP_TEST_JSON
            expected_result='suites=1 tests=4'
        elif [ "$FLUTTER_TEST_PROFILE" = password-fields ]; then
            memory=1280m
            memory_bytes=1342177280
            result_prefix=FLUTTER_PASSWORD_FIELD_TEST_JSON
            expected_result='suites=3 tests=25'
        elif [ "$FLUTTER_TEST_PROFILE" = cm-duration ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_CM_DURATION_TEST_JSON
            expected_result='suites=1 tests=9'
        elif [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
            result_prefix=FLUTTER_WINDOW_DISPATCH_TEST_JSON
            expected_result='suites=1 tests=8'
        elif [[ "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme ]]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_SETTINGS_NAVIGATION_TEST_JSON
            expected_result="suites=1 tests=$FLUTTER_SETTINGS_TEST_COUNT"
        elif [ "$FLUTTER_TEST_PROFILE" = terminal-output ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_TERMINAL_OUTPUT_TEST_JSON
            expected_result='suites=2 tests=37'
        elif [ "$FLUTTER_TEST_PROFILE" = modifier-release ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_MODIFIER_RELEASE_TEST_JSON
            expected_result='suites=5 tests=126'
        elif [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_COMBO_BOX_TEST_JSON
            expected_result='suites=2 tests=12'
        elif [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_IMAGE_QUALITY_TEST_JSON
            expected_result='suites=2 tests=33'
        elif [ "$FLUTTER_TEST_PROFILE" = auto-disconnect ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_AUTO_DISCONNECT_TEST_JSON
            expected_result='suites=13 tests=348'
        elif [ "$FLUTTER_TEST_PROFILE" = directory-ordering ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_DIRECTORY_ORDERING_TEST_JSON
            expected_result='suites=1 tests=10'
        elif [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_FILE_NAVIGATION_TEST_JSON
            expected_result='suites=8 tests=132'
        elif [ "$FLUTTER_TEST_PROFILE" = peer-data ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_PEER_DATA_TEST_JSON
            expected_result='suites=7 tests=113'
        elif [ "$FLUTTER_TEST_PROFILE" = file-columns ]; then
            memory=1792m
            memory_bytes=1879048192
            result_prefix=FLUTTER_FILE_COLUMNS_TEST_JSON
            expected_result='suites=1 tests=13'
        elif [ "$FLUTTER_TEST_PROFILE" = file-search ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_FILE_SEARCH_TEST_JSON
            expected_result='suites=1 tests=12'
        elif [ "$FLUTTER_TEST_PROFILE" = screenshot-save ]; then
            memory=2g
            memory_bytes=2147483648
            result_prefix=FLUTTER_SCREENSHOT_SAVE_TEST_JSON
            expected_result='suites=1 tests=12'
        elif [ "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_CLIPBOARD_KEYSTROKES_TEST_JSON
            expected_result='suites=1 tests=12'
        elif [ "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_VIRTUAL_MOUSE_BUTTONS_TEST_JSON
            expected_result='suites=1 tests=17'
        elif [ "$FLUTTER_TEST_PROFILE" = virtual-joystick ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_VIRTUAL_JOYSTICK_TEST_JSON
            expected_result='suites=1 tests=8'
        elif [ "$FLUTTER_TEST_PROFILE" = floating-position ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_FLOATING_POSITION_TEST_JSON
            expected_result='suites=2 tests=23'
        elif [ "$FLUTTER_TEST_PROFILE" = restart-dialog ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_RESTART_DIALOG_TEST_JSON
            expected_result='suites=1 tests=9'
        elif [ "$FLUTTER_TEST_PROFILE" = custom-scale ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_CUSTOM_SCALE_TEST_JSON
            expected_result='suites=1 tests=49'
        elif [ "$FLUTTER_TEST_PROFILE" = trackpad-speed ]; then
            memory=1792m
            memory_bytes=1879048192
            result_prefix=FLUTTER_TRACKPAD_SPEED_TEST_JSON
            expected_result='suites=2 tests=16'
        elif [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
            memory=1792m
            memory_bytes=1879048192
            result_prefix=FLUTTER_AUDIO_INPUT_TEST_JSON
            expected_result='suites=4 tests=49'
        elif [ "$FLUTTER_TEST_PROFILE" = reconnect ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_RECONNECT_TEST_JSON
            expected_result='suites=2 tests=15'
        elif [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
            memory=1792m
            memory_bytes=1879048192
            result_prefix=FLUTTER_FILE_PROGRESS_TEST_JSON
            expected_result='suites=1 tests=52'
        elif [ "$FLUTTER_TEST_PROFILE" = connect-password ]; then
            memory=3g
            memory_bytes=3221225472
            result_prefix=FLUTTER_CONNECT_PASSWORD_TEST_JSON
            expected_result='suites=1 tests=14'
        elif [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
            memory=2g
            memory_bytes=2147483648
            result_prefix=FLUTTER_CREDENTIAL_DIALOG_TEST_JSON
            expected_result='suites=10 tests=120'
        else
            result_prefix=FLUTTER_DIRECT_ADDRESS_TEST_JSON
            expected_result='suites=2 tests=45'
        fi
        source_mount+=,readonly
        source_writable=false
        if [ "$FLUTTER_TEST_PROFILE" = frame-queue ]; then
            printf 'FLUTTER_FRAME_QUEUE_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = file-metadata ]; then
            printf 'FLUTTER_FILE_METADATA_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = help-button ]; then
            printf 'FLUTTER_HELP_BUTTON_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = menu-button ]; then
            printf 'FLUTTER_MENU_BUTTON_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = hold-drag ]; then
            printf 'FLUTTER_HOLD_DRAG_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = locales ]; then
            printf 'FLUTTER_LOCALE_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = path-labels ]; then
            printf 'FLUTTER_PATH_LABEL_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = setting-checkbox ]; then
            printf 'FLUTTER_SETTING_CHECKBOX_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = draggable-divider ]; then
            printf 'FLUTTER_DRAGGABLE_DIVIDER_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = list-search ]; then
            printf 'FLUTTER_LIST_SEARCH_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = credential-badge ]; then
            printf 'FLUTTER_CREDENTIAL_BADGE_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = peer-search ]; then
            printf 'FLUTTER_PEER_SEARCH_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = tab-selection ]; then
            printf 'FLUTTER_TAB_SELECTION_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = connection-page ]; then
            printf 'FLUTTER_CONNECTION_PAGE_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = status-refresh ]; then
            printf 'FLUTTER_STATUS_REFRESH_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = share-rdp ]; then
            printf 'FLUTTER_SHARE_RDP_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = password-fields ]; then
            printf 'FLUTTER_PASSWORD_FIELD_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
            printf 'FLUTTER_WINDOW_DISPATCH_STAGE=verify-source-and-inputs\n'
        elif [[ "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme ]]; then
            printf 'FLUTTER_SETTINGS_NAVIGATION_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = terminal-output ]; then
            printf 'FLUTTER_TERMINAL_OUTPUT_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = modifier-release ]; then
            printf 'FLUTTER_MODIFIER_RELEASE_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
            printf 'FLUTTER_COMBO_BOX_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
            printf 'FLUTTER_IMAGE_QUALITY_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = auto-disconnect ]; then
            printf 'FLUTTER_AUTO_DISCONNECT_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = directory-ordering ]; then
            printf 'FLUTTER_DIRECTORY_ORDERING_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
            printf 'FLUTTER_FILE_NAVIGATION_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = peer-data ]; then
            printf 'FLUTTER_PEER_DATA_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = file-columns ]; then
            printf 'FLUTTER_FILE_COLUMNS_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = file-search ]; then
            printf 'FLUTTER_FILE_SEARCH_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = screenshot-save ]; then
            printf 'FLUTTER_SCREENSHOT_SAVE_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes ]; then
            printf 'FLUTTER_CLIPBOARD_KEYSTROKES_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons ]; then
            printf 'FLUTTER_VIRTUAL_MOUSE_BUTTONS_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = virtual-joystick ]; then
            printf 'FLUTTER_VIRTUAL_JOYSTICK_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = floating-position ]; then
            printf 'FLUTTER_FLOATING_POSITION_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = restart-dialog ]; then
            printf 'FLUTTER_RESTART_DIALOG_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = custom-scale ]; then
            printf 'FLUTTER_CUSTOM_SCALE_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = trackpad-speed ]; then
            printf 'FLUTTER_TRACKPAD_SPEED_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
            printf 'FLUTTER_AUDIO_INPUT_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = reconnect ]; then
            printf 'FLUTTER_RECONNECT_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
            printf 'FLUTTER_FILE_PROGRESS_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = connect-password ]; then
            printf 'FLUTTER_CONNECT_PASSWORD_STAGE=verify-source-and-inputs\n'
        elif [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
            printf 'FLUTTER_CREDENTIAL_DIALOG_STAGE=verify-source-and-inputs\n'
        else
            printf 'FLUTTER_DIRECT_ADDRESS_STAGE=verify-source-and-inputs\n'
        fi
    fi

    [[ "$FLUTTER_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'focused Flutter-test source commit is malformed'
    [[ "$FLUTTER_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        || fail 'focused Flutter-test source tree is malformed'
    [[ "$FLUTTER_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'focused Flutter-test source archive digest is malformed'
    [ -f "$FLUTTER_SOURCE_ARCHIVE" ] && [ ! -L "$FLUTTER_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$FLUTTER_SOURCE_ARCHIVE")" = \
             4000:4000:400:1 ] \
        || fail 'focused Flutter-test source archive metadata differs'
    source_archive_sha="$(sha256sum "$FLUTTER_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_archive_sha" = "$FLUTTER_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Flutter-test source archive digest differs'

    rm -rf -- "$source_root" "$work_root"
    mkdir "$source_root" "$work_root"
    tar -xf "$FLUTTER_SOURCE_ARCHIVE" --no-same-owner --no-same-permissions \
        -C "$source_root" \
        || fail 'cannot extract the exact focused Flutter-test source archive'
    [ "$(sha256sum "$source_root/scripts/smoke-verifier-vm-authority-guest.sh" \
              | awk '{ print $1 }')" = \
      "$(sha256sum "${BASH_SOURCE[0]}" | awk '{ print $1 }')" ] \
        || fail 'focused Flutter-test source archive differs from its guest bootstrap'
    [ -f "$source_root/scripts/verify-flutter-model-test-result.py" ] \
        && [ ! -L "$source_root/scripts/verify-flutter-model-test-result.py" ] \
        || fail 'focused Flutter-test result validator is absent or ambiguous'
    [ -f "$source_root/scripts/test-flutter-model-test-result.py" ] \
        && [ ! -L "$source_root/scripts/test-flutter-model-test-result.py" ] \
        || fail 'focused Flutter-test parser regression is absent or ambiguous'
    [ -f "$source_root/scripts/flutter-model-test-count.txt" ] \
        && [ ! -L "$source_root/scripts/flutter-model-test-count.txt" ] \
        && [ "$(stat -c '%h' -- "$source_root/scripts/flutter-model-test-count.txt")" -eq 1 ] \
        && [ "$(stat -c '%s' -- "$source_root/scripts/flutter-model-test-count.txt")" -le 5 ] \
        || fail 'focused Flutter model-test count metadata differs'
    [ -f "$source_root/scripts/online-pub-cache-output.py" ] \
        && [ ! -L "$source_root/scripts/online-pub-cache-output.py" ] \
        || fail 'focused Flutter-test Pub-cache validator is absent or ambiguous'
    [ -f "$source_root/scripts/online-input-provenance.py" ] \
        && [ ! -L "$source_root/scripts/online-input-provenance.py" ] \
        || fail 'focused Flutter-test Cargo-vendor validator is absent or ambiguous'
    install -o 0 -g 0 -m 0444 -- \
        "$source_root/scripts/verify-flutter-model-test-result.py" \
        "$result_validator"
    install -o 0 -g 0 -m 0444 -- \
        "$source_root/scripts/flutter-model-test-count.txt" "$model_count_file"
    install -o 0 -g 0 -m 0444 -- \
        "$source_root/scripts/online-pub-cache-output.py" "$pub_validator"
    install -o 0 -g 0 -m 0444 -- \
        "$source_root/scripts/online-input-provenance.py" "$cargo_validator"
    [ "$(stat -c '%u:%g:%a:%h' -- \
            "$result_validator" "$model_count_file" "$pub_validator" "$cargo_validator")" = \
      $'0:0:444:1\n0:0:444:1\n0:0:444:1\n0:0:444:1' ] \
        || fail 'focused Flutter-test immutable validator metadata differs'
    IFS= read -r model_test_count < "$model_count_file" \
        || fail 'focused Flutter model-test count is unterminated'
    [[ "$model_test_count" =~ ^[1-9][0-9]{0,3}$ ]] \
        && [ "$model_test_count" -le 4096 ] \
        && [ "$(stat -c '%s' -- "$model_count_file")" -eq \
             "$(( ${#model_test_count} + 1 ))" ] \
        || fail 'focused Flutter model-test count is malformed'
    if [ "$FLUTTER_TEST_PROFILE" = models ]; then
        expected_result="suites=30 tests=$model_test_count"
    fi
    chown -R 1000:1000 "$source_root" "$work_root"
    chmod 0700 "$work_root"

    if [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
        setpriv --reuid=1000 --regid=1000 --clear-groups --no-new-privs \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            /usr/bin/python3 -B -I -S \
                "$source_root/scripts/verify-linux-service-password-ipc.py" --repo "$source_root" \
            || fail 'supplementary password IPC source checks failed'
    fi

    mkdir "$sealed_root"
    mount -t virtiofs -o ro,nodev,nosuid,noexec rustdesk-sealed-inputs "$sealed_root" \
        || fail 'cannot mount the sealed focused-test input authority'
    SEALED_INPUTS_MOUNTED=1
    input_mount_options="$(findmnt -n -o OPTIONS --target "$sealed_root")" \
        || fail 'sealed focused-test input mount is absent'
    case ",$input_mount_options," in *,ro,*) ;; *) fail 'sealed focused-test inputs are writable' ;; esac
    case ",$input_mount_options," in *,nodev,*) ;; *) fail 'sealed focused-test inputs permit devices' ;; esac
    case ",$input_mount_options," in *,nosuid,*) ;; *) fail 'sealed focused-test inputs permit set-user-ID execution' ;; esac
    case ",$input_mount_options," in *,noexec,*) ;; *) fail 'sealed focused-test inputs permit direct execution' ;; esac

    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$flutter_archive")" = \
      "1000:1000:400:1:$SIZE_FLUTTER_LINUX" ] \
        && [ "$(sha256sum "$flutter_archive" | awk '{ print $1 }')" = \
             "$SHA256_FLUTTER_LINUX" ] \
        || fail 'sealed Flutter archive differs'
    if [ "$bridge_required" -eq 1 ]; then
        [ "$(stat -c '%u:%g:%a:%h:%s' -- "$rust_archive")" = \
          "1000:1000:400:1:$SIZE_RUST_1_75" ] \
            && [ "$(sha256sum "$rust_archive" | awk '{ print $1 }')" = \
                 "$SHA256_RUST_1_75" ] \
            || fail 'sealed Rust 1.75.0 archive differs'
        [ "$(stat -c '%u:%g:%a:%h:%s' -- "$llvm_archive")" = \
          "1000:1000:400:1:$SIZE_LLVM_15_0_6" ] \
            && [ "$(sha256sum "$llvm_archive" | awk '{ print $1 }')" = \
                 "$SHA256_LLVM_15_0_6" ] \
            || fail 'sealed LLVM 15.0.6 archive differs'
        [ "$(stat -c '%u:%g:%a:%h:%s' -- "$cargo_config")" = \
          "1000:1000:400:1:$SIZE_CARGO_VENDOR_CONFIG" ] \
            && [ "$(sha256sum "$cargo_config" | awk '{ print $1 }')" = \
                 "$SHA256_CARGO_VENDOR_CONFIG" ] \
            || fail 'sealed Cargo-vendor configuration differs'
        [ "$(stat -c '%u:%g:%a:%h:%s' -- "$frb_codegen")" = \
          "1000:1000:500:1:$SIZE_FLUTTER_PEER_FRB_CODEGEN" ] \
            && [ "$(sha256sum "$frb_codegen" | awk '{ print $1 }')" = \
                 "$SHA256_FLUTTER_PEER_FRB_CODEGEN" ] \
            || fail 'sealed FRB generator differs'
        [ -d "$cargo_vendor" ] && [ ! -L "$cargo_vendor" ] \
            && [ "$(stat -c '%u:%g:%a' -- "$cargo_vendor")" = 1000:1000:500 ] \
            || fail 'sealed Cargo-vendor root metadata differs'
        cargo_receipt="$(
            setpriv --reuid=1000 --regid=1000 --clear-groups \
                env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
                python3 -I -S "$cargo_validator" verify-subtree \
                    --tree "$cargo_vendor" \
                    --expected "$SHA256_CARGO_VENDOR_CLOSURE_V1"
        )" || fail 'sealed Cargo-vendor closure validation failed'
        [ "$cargo_receipt" = \
          "verified subtree $SHA256_CARGO_VENDOR_CLOSURE_V1" ] \
            || fail "sealed Cargo-vendor closure receipt differs: $cargo_receipt"
    fi
    [ -d "$pub_cache" ] && [ ! -L "$pub_cache" ] \
        && [ "$(stat -c '%u:%g:%a' -- "$pub_cache")" = 1000:1000:500 ] \
        || fail 'sealed Pub-cache root metadata differs'
    pub_receipt="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            python3 -I -S "$pub_validator" \
                check-complete --online "$inputs" --uid 1000 --gid 1000
    )" || fail 'sealed Pub-cache closure validation failed'
    [ "$pub_receipt" = \
      "sha256=$SHA256_PUB_CACHE_CLOSURE_V1" ] \
        || fail "sealed Pub-cache closure receipt differs: $pub_receipt"
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$builder_archive")" = \
      "1000:1000:400:1:$DEB_BUILDER_IMAGE_ARCHIVE_SIZE" ] \
        && [ "$(sha256sum "$builder_archive" | awk '{ print $1 }')" = \
             "$SHA256_DEB_BUILDER_IMAGE_ARCHIVE" ] \
        || fail 'sealed Debian-builder image archive differs'

    load_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$VERIFY_REPO/scripts/offline-image-provenance.py" verify-load \
                --archive "$builder_archive" \
                --archive-sha "$SHA256_DEB_BUILDER_IMAGE_ARCHIVE" \
                --archive-size "$DEB_BUILDER_IMAGE_ARCHIVE_SIZE" \
                --role deb-builder \
                --expected-id "$DEB_BUILDER_IMAGE_ID" \
                --base "ubuntu:18.04@${SHA256_BASEIMAGE_UBUNTU_1804}" \
                --dockerfile-sha "$SHA256_DEB_BUILDER_CERTIFICATION_DOCKERFILE" \
                --recipe-sha "$SHA256_DEB_BUILDER_DOCKERFILE" \
                --dpkg-sha "$SHA256_DEB_BUILDER_DPKG_MANIFEST" \
                --bootstrap-image-id "$DEB_BUILDER_BOOTSTRAP_IMAGE_ID" \
                --bootstrap-manifest-id "$DEB_BUILDER_BOOTSTRAP_MANIFEST_ID" \
                --source-date-epoch "$SOURCE_DATE_EPOCH_PIN" \
                --config-id "$DEB_BUILDER_CONFIG_ID" \
                --manifest-id "$DEB_BUILDER_MANIFEST_ID"
    )" || fail 'certified Debian-builder image verification/load failed'
    [ "$load_output" = "loaded and verified deb-builder $DEB_BUILDER_IMAGE_ID" ] \
        || fail "Debian-builder image receipt differs: $load_output"

    install -d -o 1000 -g 1000 -m 0700 "$work_root/pub-cache" \
        "$work_root/pub-cache/hosted" "$work_root/pub-cache/hosted-hashes" "$work_root/pub-cache/git"
    CONTAINER_ID="$(
        "$CLIENT" --host "unix://$SOCK" create \
            --name rustdesk-flutter-model-tests \
            --pull=never \
            --network=none \
            --read-only \
            --pids-limit=2048 \
            --memory="$memory" \
            --memory-swap="$memory" \
            --cpus=4 \
            --shm-size=1g \
            --ulimit nofile=8192:8192 \
            --ulimit core=0:0 \
            --cap-drop=ALL \
            --security-opt=no-new-privileges \
            --security-opt=apparmor=docker-default \
            --user 1000:1000 \
            --mount "$source_mount" \
            --mount "type=bind,source=$work_root,target=/work" \
            --mount "type=bind,source=$work_root/pub-cache,target=/online/pub-cache" \
            --mount "type=bind,source=$pub_cache/hosted,target=/online/pub-cache/hosted,readonly" \
            --mount "type=bind,source=$pub_cache/hosted-hashes,target=/online/pub-cache/hosted-hashes,readonly" \
            --mount "type=bind,source=$pub_cache/git,target=/online/pub-cache/git,readonly" \
            --mount "type=bind,source=$flutter_archive,target=/inputs/flutter.tar.xz,readonly" \
            "${toolchain_mounts[@]}" \
            --mount "type=bind,source=$result_validator,target=/authority/result.py,readonly" \
            --mount "type=bind,source=$model_count_file,target=/authority/flutter-model-test-count.txt,readonly" \
            --env "FLUTTER_TEST_PROFILE=$FLUTTER_TEST_PROFILE" \
            --env "FLUTTER_BRIDGE_REQUIRED=$bridge_required" \
            --env "RUSTDESK_FLUTTER_TOOLS_LOCK_SHA256=$SHA256_FLUTTER_TOOLS_LOCK" \
            --env "RUSTDESK_FLUTTER_VERSION=$FLUTTER_VERSION" \
            --tmpfs /tmp:rw,exec,nosuid,nodev,size=1g,mode=700,uid=1000,gid=1000 \
            --workdir /source/flutter \
            "$DEB_BUILDER_CONFIG_ID" /bin/bash --noprofile --norc -euo pipefail -c '
                set -- /sys/class/net/*
                [ "$#" -eq 1 ] && [ "$1" = /sys/class/net/lo ]
                uid= gid= cap= nnp= seccomp=
                while IFS=":" read -r key value; do
                    set -- $value
                    case "$key" in
                        Uid) uid="$1:$2:$3:$4" ;;
                        Gid) gid="$1:$2:$3:$4" ;;
                        CapEff) cap=$1 ;;
                        NoNewPrivs) nnp=$1 ;;
                        Seccomp) seccomp=$1 ;;
                    esac
                done </proc/self/status
                [ "$uid" = 1000:1000:1000:1000 ]
                [ "$gid" = 1000:1000:1000:1000 ]
                [ "$cap" = 0000000000000000 ]
                [ "$nnp" = 1 ]
                [ "$seccomp" = 2 ]
                IFS= read -r apparmor </proc/self/attr/current
                case "$apparmor" in docker-default\ *) ;; *) exit 92 ;; esac
                mkdir /work/toolchain /work/home /work/flutter-shim
                [ "$(stat -c "%u:%g:%a:%h" /authority/flutter-model-test-count.txt)" = 0:0:444:1 ]
                [ ! -w /authority/flutter-model-test-count.txt ]
                file_navigation_stage() {
                    if [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
                        printf "FLUTTER_FILE_NAVIGATION_STAGE=%s seconds=%s\n" "$1" "$SECONDS"
                    elif [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
                        printf "FLUTTER_COMBO_BOX_STAGE=%s seconds=%s\n" "$1" "$SECONDS"
                    elif [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
                        printf "FLUTTER_IMAGE_QUALITY_STAGE=%s seconds=%s\n" "$1" "$SECONDS"
                    elif [ "$FLUTTER_TEST_PROFILE" = auto-disconnect ]; then
                        printf "FLUTTER_AUTO_DISCONNECT_STAGE=%s seconds=%s\n" "$1" "$SECONDS"
                    elif [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
                        printf "FLUTTER_FILE_PROGRESS_STAGE=%s seconds=%s\n" "$1" "$SECONDS"
                    elif [ "$FLUTTER_TEST_PROFILE" = file-columns ]; then
                        printf "FLUTTER_FILE_COLUMNS_STAGE=%s seconds=%s\n" "$1" "$SECONDS"
                    fi
                }
                file_navigation_stage extract-toolchains
                flutter_excludes=(
                    --exclude=flutter/.pub-preload-cache
                    --exclude=flutter/bin/cache/flutter_web_sdk
                    "--exclude=flutter/bin/cache/artifacts/engine/android-*"
                )
                tar -C /work/toolchain "${flutter_excludes[@]}" -xf /inputs/flutter.tar.xz
                if [[ "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = audio-input ]]; then
                    for omitted in /work/toolchain/flutter/.pub-preload-cache \
                        /work/toolchain/flutter/bin/cache/flutter_web_sdk \
                        /work/toolchain/flutter/bin/cache/artifacts/engine/android-*; do
                        [ ! -e "$omitted" ] && [ ! -L "$omitted" ]
                    done
                    sdk_receipt=FLUTTER_FILE_PROGRESS_SDK
                    [ "$FLUTTER_TEST_PROFILE" != peer-search ] || sdk_receipt=FLUTTER_PEER_SEARCH_SDK
                    [ "$FLUTTER_TEST_PROFILE" != audio-input ] || sdk_receipt=FLUTTER_AUDIO_INPUT_SDK
                    printf "%s=pass android=omitted web=omitted pub_preload=omitted\n" "$sdk_receipt"
                fi
                if [ "$FLUTTER_BRIDGE_REQUIRED" -eq 1 ]; then
                    mkdir /work/cargo-home
                    rust_archive_root=rust-1.75.0-x86_64-unknown-linux-gnu
                    tar -C /work/toolchain -xf /inputs/rust.tar.xz \
                        "$rust_archive_root/install.sh" "$rust_archive_root/components" \
                        "$rust_archive_root/rust-installer-version" \
                        "$rust_archive_root/rustc" "$rust_archive_root/cargo" \
                        "$rust_archive_root/rust-std-x86_64-unknown-linux-gnu" \
                        "$rust_archive_root/rustfmt-preview"
                    llvm_root=clang+llvm-15.0.6-x86_64-linux-gnu-ubuntu-18.04
                    tar -C /work/toolchain -xf /inputs/llvm.tar.xz \
                        "$llvm_root/lib/libclang.so" \
                        "$llvm_root/lib/libclang.so.15" \
                        "$llvm_root/lib/libclang.so.15.0.6" \
                        "$llvm_root/lib/clang/15.0.6/include"
                    rust_installer=(/work/toolchain/rust-1.*/install.sh)
                    [ "${#rust_installer[@]}" -eq 1 ] && [ -f "${rust_installer[0]}" ]
                    "${rust_installer[0]}" --prefix=/work/toolchain/rustinstall \
                        --disable-ldconfig \
                        --components=rustc,cargo,rust-std-x86_64-unknown-linux-gnu,rustfmt-preview \
                        >/dev/null
                    rm -rf -- "/work/toolchain/$rust_archive_root"
                    [ ! -e "/work/toolchain/$rust_archive_root" ] \
                        && [ ! -L "/work/toolchain/$rust_archive_root" ]
                    printf "FLUTTER_DIALOG_TOOLCHAIN=pass components=rustc,cargo,rust-std,rustfmt installer=retired\n"
                    llvm_roots=(/work/toolchain/clang+llvm-*)
                    [ "${#llvm_roots[@]}" -eq 1 ] && [ -d "${llvm_roots[0]}" ]
                    LLVM_ROOT="${llvm_roots[0]}"
                    clang_headers=("$LLVM_ROOT"/lib/clang/*/include)
                    [ "${#clang_headers[@]}" -eq 1 ] && [ -d "${clang_headers[0]}" ]
                    cp /inputs/flutter_rust_bridge_codegen \
                        /work/toolchain/flutter_rust_bridge_codegen
                    chmod 0500 /work/toolchain/flutter_rust_bridge_codegen
                    export CARGO_HOME=/work/cargo-home LIBCLANG_PATH="$LLVM_ROOT/lib"
                fi
                export HOME=/work/home
                export PUB_CACHE=/online/pub-cache CI=true
                if [ "$FLUTTER_TEST_PROFILE" = file-metadata ]; then export TZ=UTC; fi
                export PUB_HOSTED_URL=https://pub.dev
                export FLUTTER_SUPPRESS_ANALYTICS=true
                export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
                export GIT_ATTR_NOSYSTEM=1 GIT_NO_REPLACE_OBJECTS=1
                export GIT_OPTIONAL_LOCKS=0
                export PATH=/work/toolchain/flutter/bin:/work/toolchain/flutter/bin/cache/dart-sdk/bin:/usr/bin:/bin
                if [ "$FLUTTER_BRIDGE_REQUIRED" -eq 1 ]; then
                    export PATH=/work/toolchain/rustinstall/bin:$PATH
                fi
                if [ "$FLUTTER_BRIDGE_REQUIRED" -eq 1 ]; then
                    {
                        printf "[net]\noffline = true\n"
                        sed "s#directory = .*#directory = \"/online/cargo-vendor\"#" \
                            /inputs/cargo-vendor-config.toml
                    } >"$CARGO_HOME/config.toml"
                fi
                cp /source/scripts/flutter-offline-shim.sh /work/flutter-shim/flutter
                chmod 0500 /work/flutter-shim/flutter
                export REAL_FLUTTER=/work/toolchain/flutter/bin/flutter
                export PATH=/work/flutter-shim:$PATH
                project_root=/source/flutter
                codegen_source=/source
                if [[ "$FLUTTER_TEST_PROFILE" = connect-password || "$FLUTTER_TEST_PROFILE" = credential-dialog || "$FLUTTER_TEST_PROFILE" = terminal-output || "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = cm-duration || "$FLUTTER_TEST_PROFILE" = desktop-theme || "$FLUTTER_TEST_PROFILE" = peer-data || "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = file-search || "$FLUTTER_TEST_PROFILE" = file-columns || "$FLUTTER_TEST_PROFILE" = screenshot-save || "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes || "$FLUTTER_TEST_PROFILE" = floating-position || "$FLUTTER_TEST_PROFILE" = virtual-joystick || "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons || "$FLUTTER_TEST_PROFILE" = restart-dialog || "$FLUTTER_TEST_PROFILE" = custom-scale || "$FLUTTER_TEST_PROFILE" = trackpad-speed || "$FLUTTER_TEST_PROFILE" = audio-input || "$FLUTTER_TEST_PROFILE" = reconnect || "$FLUTTER_TEST_PROFILE" = connection-page || "$FLUTTER_TEST_PROFILE" = status-refresh || "$FLUTTER_TEST_PROFILE" = credential-badge || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = tab-selection || "$FLUTTER_TEST_PROFILE" = file-navigation || "$FLUTTER_TEST_PROFILE" = directory-ordering || "$FLUTTER_TEST_PROFILE" = modifier-release || "$FLUTTER_TEST_PROFILE" = auto-disconnect || "$FLUTTER_TEST_PROFILE" = combo-box || "$FLUTTER_TEST_PROFILE" = image-quality ]]; then
                    cp -a /source /work/source
                    codegen_source=/work/source
                    project_root=/work/source/flutter
                elif [ "$FLUTTER_TEST_PROFILE" != models ]; then
                    cp -a /source/flutter /work/project
                    project_root=/work/project
                fi
                cd "$project_root"
                project_lock="$(sha256sum pubspec.lock | awk "{print \$1}")"
                tools_lock="$(sha256sum /work/toolchain/flutter/packages/flutter_tools/pubspec.lock | awk "{print \$1}")"
                file_navigation_stage offline-pub
                if ! (cd /work/toolchain/flutter/packages/flutter_tools \
                    && dart pub get --offline --enforce-lockfile) \
                    >/work/tools-pub.out 2>/work/tools-pub.err; then
                    tail -n 120 /work/tools-pub.out /work/tools-pub.err >&2
                    exit 1
                fi
                /source/scripts/finalize-flutter-tools-offline.sh \
                    /work/toolchain/flutter \
                    "$RUSTDESK_FLUTTER_VERSION" \
                    "$RUSTDESK_FLUTTER_TOOLS_LOCK_SHA256"
                [ "$(flutter --version --machine | /usr/bin/python3 -c "import json,sys; print(json.load(sys.stdin)[\"frameworkVersion\"])")" = "$RUSTDESK_FLUTTER_VERSION" ]
                if ! "$REAL_FLUTTER" config --no-analytics \
                    >/work/flutter-config.out 2>/work/flutter-config.err; then
                    tail -n 120 /work/flutter-config.out /work/flutter-config.err >&2
                    exit 1
                fi
                [ "$(stat -c %s /work/flutter-config.out)" -le 1048576 ]
                [ "$(stat -c %s /work/flutter-config.err)" -le 1048576 ]
                if ! flutter pub get --offline --enforce-lockfile \
                    >/work/project-pub.out 2>/work/project-pub.err; then
                    tail -n 120 /work/project-pub.out /work/project-pub.err >&2
                    exit 1
                fi
                [ "$tools_lock" = "$(sha256sum /work/toolchain/flutter/packages/flutter_tools/pubspec.lock | awk "{print \$1}")" ]
                [ "$project_lock" = "$(sha256sum pubspec.lock | awk "{print \$1}")" ]
                format_status=0
                : >/work/format.diff
                : >/work/format.err
                format_paths=(lib/models/latest_frame_queue.dart test/latest_frame_queue_test.dart)
                if [ "$FLUTTER_TEST_PROFILE" = direct-address ]; then
                    format_paths=(lib/common/formatter/direct_address.dart lib/common/formatter/port_number.dart lib/common/widgets/rdp_port_field.dart test/address_validator_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = file-metadata ]; then
                    format_paths=(lib/models/file_timestamp.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = help-button ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = menu-button ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = keyboard-layout ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = hold-drag ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = locales ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = path-labels ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = setting-checkbox ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = draggable-divider ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = list-search ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = credential-badge ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = peer-search ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = tab-selection ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = connection-page ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = status-refresh ]; then
                    format_paths=(test/server_status_refresh_loop_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = share-rdp ]; then
                    format_paths=(lib/models/share_rdp_change_lifecycle.dart test/share_rdp_change_lifecycle_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = password-fields ]; then
                    format_paths=(lib/common/widgets/password_text_field.dart test/password_text_field_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = cm-duration ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
                    format_paths=(test/desktop_window_dispatch_test.dart)
                elif [[ "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme ]]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = terminal-output ]; then
                    format_paths=(lib/models/terminal_model.dart lib/models/terminal_output_decoder.dart test/terminal_output_decoder_test.dart test/terminal_model_lifecycle_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = modifier-release ]; then
                    format_paths=(test/input_modifier_release_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = auto-disconnect ]; then
                    format_paths=(test/auto_disconnect_timeout_dialog_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = directory-ordering ]; then
                    format_paths=(test_probes/file_navigation_ordering_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = peer-data ]; then
                    format_paths=(lib/models/peer_model.dart test/peer_decode_test.dart test/peer_tab_cache_test.dart test/autocomplete_peer_tile_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = file-columns ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = file-search ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = screenshot-save ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = virtual-joystick ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = floating-position ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = restart-dialog ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = custom-scale ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = trackpad-speed ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = reconnect ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = connect-password ]; then
                    format_paths=(lib/common/widgets/connect_password_dialog.dart test/connect_password_dialog_lifecycle_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
                    format_paths=()
                elif [ "$FLUTTER_TEST_PROFILE" = models ]; then
                    format_paths+=(
                        lib/models/android_permission_request_coordinator.dart
                        lib/models/rgba_publication_order.dart
                        lib/models/terminal_connection_pool.dart
                        lib/common/mobile_connection_navigation.dart
                        lib/common/widgets/overlay.dart
                        lib/common/remote_key_routing.dart
                        lib/common/widgets/permanent_password_dialog.dart
                        lib/common/widgets/custom_password.dart
                        lib/models/reconnect_schedule_authority.dart
                        lib/mobile/pages/remote_page.dart
                        lib/mobile/pages/view_camera_page.dart
                        test/blockable_overlay_test.dart
                        test/android_permission_request_coordinator_test.dart
                        test/remote_key_routing_test.dart
                        test/permanent_password_dialog_lifecycle_test.dart
                        test/reconnect_schedule_authority_test.dart
                        test/rgba_publication_order_test.dart
                        test/rgba_presenter_test.dart
                        test/display_view_test.dart
                    )
                fi
                for format_path in "${format_paths[@]}"; do
                    formatted=/work/$(basename "$format_path").formatted
                    if ! dart format --output=show "$format_path" \
                        >"$formatted" 2>>/work/format.err; then
                        tail -c 1048576 /work/format.err >&2
                        exit 1
                    fi
                    format_summary="$(tail -n 1 "$formatted")"
                    [[ "$format_summary" =~ ^Formatted\ 1\ file\ \([01]\ changed\)\ in\ [0-9.]+\ seconds\.$ ]]
                    sed -i "\$d" "$formatted"
                    if ! diff -u "$format_path" "$formatted" \
                        >>/work/format.diff; then
                        format_status=1
                    fi
                done
                [ "$(stat -c %s /work/format.diff)" -le 1048576 ]
                [ "$(stat -c %s /work/format.err)" -le 1048576 ]
                if [ "$format_status" -ne 0 ]; then
                    cat /work/format.diff >&2
                    cat /work/format.err >&2
                    # The complete profile reports its tests before it fails on this.
                    [ "$FLUTTER_TEST_PROFILE" = models ] || exit 1
                fi
                if [ "$FLUTTER_BRIDGE_REQUIRED" -eq 1 ]; then
                    codegen_log=/work/codegen.log
                    codegen_flags=()
                    if [[ "$FLUTTER_TEST_PROFILE" = file-navigation || "$FLUTTER_TEST_PROFILE" = connect-password || "$FLUTTER_TEST_PROFILE" = file-columns ]]; then
                        codegen_flags=(--no-build-runner)
                        file_navigation_codegen_started=$SECONDS
                    fi
                    file_navigation_stage generate-bridge
                    if ! (cd "$codegen_source" && \
                        /work/toolchain/flutter_rust_bridge_codegen \
                            "${codegen_flags[@]}" \
                            --rust-input ./src/flutter_ffi.rs \
                            --dart-output ./flutter/lib/generated_bridge.dart \
                            --llvm-path "$LLVM_ROOT" \
                            --llvm-compiler-opts="-I${clang_headers[0]}") \
                        >"$codegen_log" 2>&1; then
                        tail -n 160 "$codegen_log" >&2
                        exit 1
                    fi
                    [ "$(stat -c %s "$codegen_log")" -le 1048576 ]
                    ! grep -Fq "[SEVERE]" "$codegen_log" \
                        || { tail -n 160 "$codegen_log" >&2; exit 1; }
                    if [[ "$FLUTTER_TEST_PROFILE" = file-navigation || "$FLUTTER_TEST_PROFILE" = connect-password || "$FLUTTER_TEST_PROFILE" = file-columns ]]; then
                        file_navigation_stage generate-freezed
                        freezed_log=/work/freezed.log
                        if ! (timeout --signal=TERM --kill-after=5s 90s \
                                flutter pub run build_runner build \
                                    --delete-conflicting-outputs --fail-on-severe \
                                    --enable-experiment=class-modifiers \
                                    --build-filter=lib/generated_bridge.freezed.dart \
                            && dart format --line-length 80 \
                                lib/generated_bridge.freezed.dart) \
                                >"$freezed_log" 2>&1; then
                            tail -n 160 "$freezed_log" >&2
                            exit 1
                        fi
                        [ "$(stat -c %s "$freezed_log")" -le 1048576 ]
                    fi
                    for generated in \
                        "$codegen_source/src/bridge_generated.rs" \
                        "$codegen_source/src/bridge_generated.io.rs" \
                        "$codegen_source/flutter/lib/generated_bridge.dart" \
                        "$codegen_source/flutter/lib/generated_bridge.freezed.dart"; do
                        [ -s "$generated" ] && [ ! -L "$generated" ]
                        if grep -Eq "main_get_uuid|mainGetUuid|main_check_hwcodec|mainCheckHwcodec|main_get_license|mainGetLicense|main_set_env|mainSetEnv" "$generated"; then
                            echo "Retired UI export remains in a generated bridge" >&2
                            exit 1
                        else
                            [ "$?" -eq 1 ] || exit 1
                        fi
                        if [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
                            if grep -Eq "isSharedPassword|is_shared_password|shared_password" "$generated"; then
                                echo "Retired password-source flag remains in a generated bridge" >&2
                                exit 1
                            else
                                [ "$?" -eq 1 ] || exit 1
                            fi
                        fi
                    done
                    printf "FLUTTER_DEVICE_ID_EXPORT=absent generated=4 rust_sha256=%s io_sha256=%s dart_sha256=%s freezed_sha256=%s\n" \
                        "$(sha256sum "$codegen_source/src/bridge_generated.rs" | cut -d " " -f 1)" \
                        "$(sha256sum "$codegen_source/src/bridge_generated.io.rs" | cut -d " " -f 1)" \
                        "$(sha256sum lib/generated_bridge.dart | cut -d " " -f 1)" \
                        "$(sha256sum lib/generated_bridge.freezed.dart | cut -d " " -f 1)"
                    if [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
                        printf "FLUTTER_FILE_NAVIGATION_GENERATED=pass mode=filtered-freezed seconds=%s rust_sha256=%s io_sha256=%s dart_sha256=%s freezed_sha256=%s\n" \
                            "$((SECONDS - file_navigation_codegen_started))" \
                            "$(sha256sum "$codegen_source/src/bridge_generated.rs" | cut -d " " -f 1)" \
                            "$(sha256sum "$codegen_source/src/bridge_generated.io.rs" | cut -d " " -f 1)" \
                            "$(sha256sum lib/generated_bridge.dart | cut -d " " -f 1)" \
                            "$(sha256sum lib/generated_bridge.freezed.dart | cut -d " " -f 1)"
                    fi
                    sed -i "s/ffi.NativeFunction<ffi.Bool Function(DartPort/ffi.NativeFunction<ffi.Uint8 Function(DartPort/g" \
                        "$codegen_source/flutter/lib/generated_bridge.dart"
                    if [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
                        file_navigation_bridge_before=$(sha256sum \
                            lib/generated_bridge.dart lib/generated_bridge.freezed.dart)
                    fi
                fi
                [ "$project_lock" = "$(sha256sum pubspec.lock | awk "{print \$1}")" ]
                tests=(test/latest_frame_queue_test.dart)
                test_budget=90s
                test_concurrency=4
                if [ "$FLUTTER_TEST_PROFILE" = direct-address ]; then
                    python3 -B -I -S /source/scripts/prepare-address-restore-probe.py prepare
                    tests=(test/address_validator_test.dart test_probes/address_restore_probe_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = file-metadata ]; then
                    python3 -B -I -S /source/scripts/prepare-file-metadata-probe.py /source /work/project
                    tests=(test_probes/file_metadata_probe_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = help-button ]; then
                    python3 -B -I -S /source/scripts/prepare-help-button-probe.py /source /work/project
                    tests=(test_probes/fixed_width_button_probe_test.dart test_probes/fixed_width_button_layout_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = menu-button ]; then
                    python3 -B -I -S /source/scripts/prepare-help-button-probe.py /source /work/project
                    python3 -B -I -S /source/scripts/prepare-toolbar-button-probe.py /source /work/project
                    python3 -B -I -S /source/scripts/prepare-connection-menu-probe.py /source /work/project
                    python3 -B -I -S /source/scripts/prepare-file-menu-probe.py /source /work/project
                    cmp /source/flutter/lib/common/widgets/popup_menu_position.dart lib/common/widgets/popup_menu_position.dart
                    cmp /source/flutter/lib/desktop/widgets/material_mod_popup_menu.dart lib/desktop/widgets/material_mod_popup_menu.dart
                    cmp /source/flutter/test/popup_menu_position_test.dart test/popup_menu_position_test.dart
                    printf "POPUP_MENU_SOURCE=helper:%s menu:%s tests:%s\n" \
                        "$(sha256sum lib/common/widgets/popup_menu_position.dart | cut -d " " -f 1)" \
                        "$(sha256sum lib/desktop/widgets/material_mod_popup_menu.dart | cut -d " " -f 1)" \
                        "$(sha256sum test/popup_menu_position_test.dart | cut -d " " -f 1)"
                    tests=(test_probes/toolbar_button_probe_test.dart test/menu_button_test.dart test_probes/fixed_width_button_probe_test.dart test/popup_menu_position_test.dart test_probes/connection_menu_probe_test.dart test_probes/file_menu_probe_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = keyboard-layout ]; then
                    python3 -B -I -S /source/scripts/prepare-keyboard-layout-probe.py /source /work/project
                    tests=(test_probes/keyboard_layout_probe_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = hold-drag ]; then
                    tests=(test/hold_tap_move_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = locales ]; then
                    tests=(test/locales_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = path-labels ]; then
                    tests=(test/start_ellipsis_text_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = setting-checkbox ]; then
                    tests=(test/setting_checkbox_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = draggable-divider ]; then
                    tests=(test/draggable_divider_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = list-search ]; then
                    tests=(test/list_search_action_listener_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = credential-badge ]; then
                    tests=(test/peer_credential_badge_test.dart test/peer_credential_badge_accessibility_test.dart)
                    test_budget=120s
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = peer-search ]; then
                    python3 -B -I -S /source/scripts/prepare-peer-search-probe.py prepare
                    tests=(test_probes/peer_search_probe_test.dart)
                    test_budget=120s
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = tab-selection ]; then
                    python3 -B -I -S /source/scripts/prepare-tab-selection-probe.py prepare
                    tests=(test_probes/tab_selection_probe_test.dart test/desktop_tab_retirement_test.dart)
                    test_budget=120s
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = connection-page ]; then
                    python3 -B -I -S /source/scripts/prepare-connection-page-probe.py prepare
                    tests=(test_probes/connection_page_probe_test.dart test_probes/mobile_navigation_probe_test.dart)
                    test_budget=120s
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = status-refresh ]; then
                    python3 -B -I -S /source/scripts/prepare-listener-status-probe.py prepare
                    tests=(test/server_status_refresh_loop_test.dart test_probes/listener_status_probe_test.dart)
                    test_budget=120s
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = share-rdp ]; then
                    tests=(test/share_rdp_change_lifecycle_test.dart)
                elif [ "$FLUTTER_TEST_PROFILE" = password-fields ]; then
                    python3 -B -I -S /source/scripts/prepare-password-focus-probe.py prepare
                    tests=(test/password_text_field_test.dart test_probes/password_focus_probe_test.dart test_probes/connect_password_dialog_lifecycle_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = cm-duration ]; then
                    python3 -B -I -S /source/scripts/prepare-cm-duration-probe.py prepare
                    tests=(test_probes/cm_duration_probe_test.dart)
                    test_budget=120s
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
                    tests=(test/desktop_window_dispatch_test.dart)
                elif [[ "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme ]]; then
                    python3 -B -I -S /source/scripts/prepare-settings-navigation-probe.py prepare
                    tests=(test_probes/settings_navigation_probe_test.dart)
                    test_budget=120s
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = terminal-output ]; then
                    tests=(test/terminal_output_decoder_test.dart test/terminal_model_lifecycle_test.dart)
                    test_budget=120s
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = modifier-release ]; then
                    python3 -B -I -S /source/scripts/prepare-relative-mouse-probe.py prepare
                    tests=(test/input_modifier_release_test.dart test/input_mouse_buttons_test.dart test/trackpad_fling_test.dart test/input_side_buttons_test.dart test_probes/relative_mouse_enable_probe_test.dart)
                    test_budget=120s
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
                    tests=(test/setting_option_mutation_test.dart test/combo_box_layout_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
                    tests=(test/setting_option_mutation_test.dart test/quality_monitor_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = auto-disconnect ]; then
                    tests=(test/auto_disconnect_timeout_dialog_test.dart test/auto_disconnect_timeout_field_test.dart test/setting_option_mutation_test.dart test/keyboard_layout_type_chooser_test.dart test/trackpad_speed_dialog_test.dart test/input_keyboard_mode_test.dart test/custom_scale_controls_test.dart test/scroll_preferences_test.dart test/owned_image_paint_test.dart test/reverse_mouse_wheel_test.dart test/two_finger_tap_test.dart test/custom_touch_gestures_test.dart test/hold_tap_move_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = directory-ordering ]; then
                    tests=(test_probes/file_navigation_ordering_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
                    tests=(test/file_navigation_sort_test.dart test/file_hostile_listing_test.dart test/file_command_session_ownership_test.dart test/file_dialog_event_loop_test.dart test/file_conflict_dialog_test.dart test/file_rename_dialog_test.dart test/peer_removal_test.dart test/peer_credential_badge_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = peer-data ]; then
                    tests=(test/peer_model_test.dart test/global_event_dispatcher_test.dart test/peer_decode_test.dart test/peer_tab_cache_test.dart test/autocomplete_peer_tile_test.dart test/all_peers_loader_test.dart test/chat_history_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = file-columns ]; then
                    python3 -B -I -S /source/scripts/prepare-file-columns-probe.py prepare
                    tests=(test_probes/file_columns_probe_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = file-search ]; then
                    python3 -B -I -S /source/scripts/prepare-file-search-probe.py prepare
                    tests=(test_probes/file_search_probe_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = screenshot-save ]; then
                    python3 -B -I -S /source/scripts/prepare-screenshot-save-probe.py prepare
                    tests=(test_probes/screenshot_save_probe_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes ]; then
                    python3 -B -I -S /source/scripts/prepare-clipboard-keystrokes-probe.py prepare
                    tests=(test_probes/clipboard_keystrokes_probe_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons ]; then
                    python3 -B -I -S /source/scripts/prepare-virtual-mouse-probe.py prepare
                    tests=(test_probes/virtual_mouse_button_probe_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = virtual-joystick ]; then
                    tests=(test/virtual_joystick_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = floating-position ]; then
                    python3 -B -I -S /source/scripts/prepare-window-position-probe.py prepare
                    tests=(test/draggable_position_test.dart test_probes/window_position_probe_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = restart-dialog ]; then
                    tests=(test/remote_restart_dialog_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = custom-scale ]; then
                    tests=(test/custom_scale_controls_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = trackpad-speed ]; then
                    tests=(test/trackpad_speed_accessibility_test.dart test/trackpad_speed_dialog_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
                    python3 -B -I -S /source/scripts/prepare-cm-audio-probe.py prepare
                    tests=(test/audio_input_selection_test.dart test/setting_option_mutation_test.dart test_probes/cm_audio_probe_test.dart test_probes/cm_voice_controls_probe_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = reconnect ]; then
                    tests=(test/reconnect_backoff_test.dart test/reconnect_schedule_authority_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
                    tests=(test/file_progress_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = connect-password ]; then
                    tests=(test/connect_password_dialog_lifecycle_test.dart)
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
                    tests=(
                        test/windows_session_dialog_test.dart
                        test/peer_model_test.dart
                        test/global_event_dispatcher_test.dart
                        test/connect_password_dialog_lifecycle_test.dart
                        test/permanent_password_dialog_lifecycle_test.dart
                        test/password_text_field_test.dart
                        test/password_field_semantics_test.dart
                        test/dialog_close_ownership_test.dart
                        test/blockable_overlay_test.dart
                        test/file_command_session_ownership_test.dart
                    )
                    test_budget=120s
                    test_concurrency=1
                elif [ "$FLUTTER_TEST_PROFILE" = models ]; then
                    tests=(
                        test/global_event_dispatcher_test.dart
                        test/server_status_refresh_loop_test.dart
                        test/server_model_test.dart
                        test/display_selection_queue_test.dart
                        test/file_command_session_ownership_test.dart
                        test/file_dialog_event_loop_test.dart
                        test/mobile_file_session_lifecycle_test.dart
                        test/session_event_queue_test.dart
                        test/latest_frame_queue_test.dart
                        test/session_stream_finality_test.dart
                        test/mobile_session_start_queue_test.dart
                        test/desktop_texture_lifecycle_test.dart
                        test/desktop_tab_retirement_test.dart
                        test/desktop_window_dispatch_test.dart
                        test/presentation_recovery_test.dart
                        test/reconnect_schedule_authority_test.dart
                        test/rgba_publication_order_test.dart
                        test/rgba_presenter_test.dart
                        test/display_view_test.dart
                        test/owned_image_paint_test.dart
                        test/cm_file_owner_test.dart
                        test/input_modifier_utils_test.dart
                        test/blockable_overlay_test.dart
                        test/custom_cursor_registry_test.dart
                        test/start_ellipsis_text_test.dart
                        test/permanent_password_dialog_lifecycle_test.dart
                        test/android_permission_request_coordinator_test.dart
                        test/remote_key_routing_test.dart
                        test/terminal_output_decoder_test.dart
                        test/terminal_model_lifecycle_test.dart
                    )
                    [ "${#tests[@]}" -eq 30 ]
                    test_budget=900s
                fi
                test_name_filter=()
                if [ "$FLUTTER_TEST_PROFILE" = recording-directory ]; then
                    test_name_filter=(--name "^recording directory ")
                fi
                if [ "$FLUTTER_TEST_PROFILE" = mobile-build-date ]; then
                    test_name_filter=(--name "^mobile build date ")
                fi
                if [ "$FLUTTER_TEST_PROFILE" = settings-sidebar ]; then
                    test_name_filter=(--name "^settings sidebar ")
                fi
                if [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
                    test_name_filter=(--name "^combo ")
                fi
                if [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
                    test_name_filter=(--name "^quality ")
                fi
                if [ "$FLUTTER_TEST_PROFILE" = desktop-theme ]; then
                    test_name_filter=(--name "^(desktop home|desktop theme|mobile theme|recording directory|settings )")
                fi
                if [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
                    test_name_filter=(--name "^audio ")
                fi
                test_fail_fast=()
                if [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
                    test_fail_fast=(--fail-fast)
                fi
                for test_path in "${tests[@]}"; do
                    [ -f "$test_path" ] && [ ! -L "$test_path" ]
                done
                if [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
                    /bin/bash /source/scripts/run-linux-window-channel-tests.sh
                fi
                file_navigation_stage execute-tests
                run_flutter_tests() {
                    timeout --signal=TERM --kill-after=10s "$test_budget" \
                        flutter test --no-pub --reporter json --concurrency="$test_concurrency" \
                            --timeout=30s "${test_fail_fast[@]}" "${test_name_filter[@]}" "${tests[@]}"
                }
                test_status=0
                if [[ "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme || "$FLUTTER_TEST_PROFILE" = file-navigation ]]; then
                    run_flutter_tests 2>/work/test.err | tee /work/test.json || test_status=$?
                else
                    run_flutter_tests >/work/test.json 2>/work/test.err || test_status=$?
                fi
                if [ "$FLUTTER_TEST_PROFILE" = connection-page ]; then
                    python3 -B -I -S /source/scripts/prepare-connection-page-probe.py verify
                fi
                if [ "$FLUTTER_TEST_PROFILE" = direct-address ]; then
                    python3 -B -I -S /source/scripts/prepare-address-restore-probe.py verify
                    for relative in lib/common/widgets/rdp_port_field.dart lib/common/widgets/peer_card.dart lib/common/formatter/port_number.dart test/address_validator_test.dart; do
                        cmp "/source/flutter/$relative" "$relative"
                    done
                    printf "RDP_PORT_SOURCE=pass field=%s consumer=%s tests=%s copies=exact\n" \
                        "$(sha256sum lib/common/widgets/rdp_port_field.dart | cut -d " " -f 1)" \
                        "$(sha256sum lib/common/widgets/peer_card.dart | cut -d " " -f 1)" \
                        "$(sha256sum test/address_validator_test.dart | cut -d " " -f 1)"
                fi
                if [ "$FLUTTER_TEST_PROFILE" = hold-drag ]; then
                    cmp /source/flutter/lib/common/widgets/gestures.dart lib/common/widgets/gestures.dart
                    cmp /source/flutter/test/hold_tap_move_test.dart test/hold_tap_move_test.dart
                    printf "HOLD_DRAG_SOURCE=pass recognizer=%s tests=%s copies=exact\n" \
                        "$(sha256sum lib/common/widgets/gestures.dart | cut -d " " -f 1)" \
                        "$(sha256sum test/hold_tap_move_test.dart | cut -d " " -f 1)"
                fi
                if [ "$FLUTTER_TEST_PROFILE" = keyboard-layout ]; then
                    python3 -B -I -S /source/scripts/prepare-keyboard-layout-probe.py /source /work/project verify
                    cat /work/test.json
                fi
                if [[ "$FLUTTER_TEST_PROFILE" = credential-dialog || "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = audio-input ]]; then
                    IFS= read -r memory_limit </sys/fs/cgroup/memory.max
                    IFS= read -r memory_peak </sys/fs/cgroup/memory.peak
                    if [[ "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = audio-input ]]; then
                        [ "$memory_limit" = 1879048192 ]
                        memory_receipt=FLUTTER_FILE_PROGRESS_MEMORY
                        [ "$FLUTTER_TEST_PROFILE" != peer-search ] || memory_receipt=FLUTTER_PEER_SEARCH_MEMORY
                        [ "$FLUTTER_TEST_PROFILE" != audio-input ] || memory_receipt=FLUTTER_AUDIO_INPUT_MEMORY
                    else
                        [ "$memory_limit" = 2147483648 ]
                        memory_receipt=FLUTTER_DIALOG_MEMORY
                    fi
                    [[ "$memory_peak" =~ ^[0-9]+$ ]]
                    memory_oom= memory_oom_kill=
                    while read -r event value; do
                        case "$event" in
                            oom) memory_oom=$value ;;
                            oom_kill) memory_oom_kill=$value ;;
                        esac
                    done </sys/fs/cgroup/memory.events
                    printf "%s=observed limit=%s peak=%s oom=%s oom_kill=%s\n" \
                        "$memory_receipt" "$memory_limit" "$memory_peak" "$memory_oom" "$memory_oom_kill"
                    [ "$memory_oom:$memory_oom_kill" = 0:0 ]
                fi
                if [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
                    for relative in lib/common.dart lib/common/widgets/dialog.dart lib/common/widgets/overlay.dart lib/models/model.dart test/windows_session_dialog_test.dart; do
                        cmp "/source/flutter/$relative" "$relative"
                    done
                    printf "WINDOWS_SESSION_CHOOSER_SOURCE=pass dialog=%s tests=%s copies=exact\n" \
                        "$(sha256sum lib/common/widgets/dialog.dart | cut -d " " -f 1)" \
                        "$(sha256sum test/windows_session_dialog_test.dart | cut -d " " -f 1)"
                    cat /work/test.json
                fi
                if [ "$FLUTTER_TEST_PROFILE" = screenshot-save ]; then
                    python3 -B -I -S /source/scripts/prepare-screenshot-save-probe.py verify
                    cat /work/test.json
                fi
                if [ "$FLUTTER_TEST_PROFILE" = cm-duration ]; then
                    python3 -B -I -S /source/scripts/prepare-cm-duration-probe.py verify
                fi
                if [ "$test_status" -ne 0 ]; then
                    [[ "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme || "$FLUTTER_TEST_PROFILE" = file-navigation ]] || tail -c 4194304 /work/test.json >&2
                    tail -c 1048576 /work/test.err >&2
                    exit 1
                fi
                [ "$(stat -c %s /work/test.err)" -le 1048576 ]
                [ ! -s /work/test.err ] || tail -n 120 /work/test.err >&2
                file_navigation_stage validate-results
                if [[ "$FLUTTER_TEST_PROFILE" = connection-page || "$FLUTTER_TEST_PROFILE" = status-refresh || "$FLUTTER_TEST_PROFILE" = direct-address || "$FLUTTER_TEST_PROFILE" = hold-drag || "$FLUTTER_TEST_PROFILE" = menu-button || "$FLUTTER_TEST_PROFILE" = help-button || "$FLUTTER_TEST_PROFILE" = password-fields || "$FLUTTER_TEST_PROFILE" = custom-scale ]]; then
                    cat /work/test.json
                fi
                parser_args=()
                if [[ "$FLUTTER_TEST_PROFILE" = connect-password || "$FLUTTER_TEST_PROFILE" = credential-dialog ]]; then
                    parser_args=("--$FLUTTER_TEST_PROFILE")
                fi
                if [ "$FLUTTER_TEST_PROFILE" = cm-duration ]; then
                    cat /work/test.json
                    parser_args=(--cm-duration)
                fi
                if [ "$FLUTTER_TEST_PROFILE" = direct-address ]; then
                    parser_args=(--direct-address)
                fi
                if [[ "$FLUTTER_TEST_PROFILE" = floating-position || "$FLUTTER_TEST_PROFILE" = path-labels ]]; then
                    parser_args=("--$FLUTTER_TEST_PROFILE")
                fi
                if [[ "$FLUTTER_TEST_PROFILE" = connection-page || "$FLUTTER_TEST_PROFILE" = status-refresh || "$FLUTTER_TEST_PROFILE" = combo-box || "$FLUTTER_TEST_PROFILE" = image-quality || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme || "$FLUTTER_TEST_PROFILE" = restart-dialog || "$FLUTTER_TEST_PROFILE" = custom-scale || "$FLUTTER_TEST_PROFILE" = modifier-release ]]; then
                    parser_args=("--$FLUTTER_TEST_PROFILE")
                fi
                if [[ "$FLUTTER_TEST_PROFILE" = screenshot-save || "$FLUTTER_TEST_PROFILE" = locales || "$FLUTTER_TEST_PROFILE" = draggable-divider || "$FLUTTER_TEST_PROFILE" = file-columns || "$FLUTTER_TEST_PROFILE" = trackpad-speed || "$FLUTTER_TEST_PROFILE" = menu-button || "$FLUTTER_TEST_PROFILE" = help-button || "$FLUTTER_TEST_PROFILE" = password-fields || "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = audio-input || "$FLUTTER_TEST_PROFILE" = peer-data ]]; then
                    parser_args=("--$FLUTTER_TEST_PROFILE")
                fi
                if [ "$FLUTTER_TEST_PROFILE" = reconnect ]; then
                    cat /work/test.json
                    parser_args=(--reconnect)
                fi
                if [ "$FLUTTER_TEST_PROFILE" = restart-dialog ]; then
                    cat /work/test.json
                    parser_args=(--restart-dialog)
                fi
                /usr/bin/python3 -I -S /source/scripts/test-flutter-model-test-result.py "${parser_args[@]}"
                printf "FLUTTER_TEST_RESULT_PARSER=pass tests=4\n"
                result_arguments=()
                [ "$FLUTTER_TEST_PROFILE" != models ] \
                    || result_arguments=(--test-directory /source/flutter/test)
                if ! /usr/bin/python3 -I -S /authority/result.py \
                        /work/test.json --profile "$FLUTTER_TEST_PROFILE" "${result_arguments[@]}"; then
                    tail -c 4194304 /work/test.json >&2
                    exit 1
                fi
                if [ "$format_status" -ne 0 ]; then
                    echo "FLUTTER_TEST_FORMAT=fail (the diff is above)" >&2
                    exit 1
                fi
                file_navigation_stage source-postconditions
                if [[ "$FLUTTER_TEST_PROFILE" = menu-button || "$FLUTTER_TEST_PROFILE" = help-button || "$FLUTTER_TEST_PROFILE" = locales || "$FLUTTER_TEST_PROFILE" = path-labels || "$FLUTTER_TEST_PROFILE" = setting-checkbox || "$FLUTTER_TEST_PROFILE" = draggable-divider || "$FLUTTER_TEST_PROFILE" = list-search || "$FLUTTER_TEST_PROFILE" = file-search || "$FLUTTER_TEST_PROFILE" = file-columns || "$FLUTTER_TEST_PROFILE" = screenshot-save || "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes || "$FLUTTER_TEST_PROFILE" = floating-position || "$FLUTTER_TEST_PROFILE" = virtual-joystick || "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons || "$FLUTTER_TEST_PROFILE" = custom-scale || "$FLUTTER_TEST_PROFILE" = trackpad-speed || "$FLUTTER_TEST_PROFILE" = audio-input || "$FLUTTER_TEST_PROFILE" = credential-badge || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = tab-selection || "$FLUTTER_TEST_PROFILE" = auto-disconnect || "$FLUTTER_TEST_PROFILE" = combo-box || "$FLUTTER_TEST_PROFILE" = image-quality || "$FLUTTER_TEST_PROFILE" = share-rdp || "$FLUTTER_TEST_PROFILE" = connect-password || "$FLUTTER_TEST_PROFILE" = modifier-release ]]; then
                    cat /work/test.json
                fi
                if [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
                    grep -E "FILE_NUMERIC_SORT |FILE_SORT_ENTRIES " /work/test.json
                    [ "$file_navigation_bridge_before" = "$(sha256sum \
                        lib/generated_bridge.dart lib/generated_bridge.freezed.dart)" ]
                    printf "FLUTTER_FILE_NAVIGATION_BRIDGE_USE=pass dart_sha256=%s freezed_sha256=%s unchanged=before-after\n" \
                        "$(sha256sum lib/generated_bridge.dart | cut -d " " -f 1)" \
                        "$(sha256sum lib/generated_bridge.freezed.dart | cut -d " " -f 1)"
                fi
                if [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
                    if grep -Eq "mainLoadRecentPeersForAb|main_load_recent_peers_for_ab" \
                        lib/generated_bridge.dart \
                        "$codegen_source/src/bridge_generated.rs" \
                        "$codegen_source/src/bridge_generated.io.rs"; then
                        echo "Retired address-book loader remains in a fresh bridge" >&2
                        exit 1
                    else
                        [ "$?" -eq 1 ] || exit 1
                    fi
                    printf "FLUTTER_PEER_METADATA_BRIDGE=pass retired_loader=absent dart=fresh rust=fresh\n"
                    printf "DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh\n"
                fi
                if [ "$FLUTTER_TEST_PROFILE" != models ]; then
                    if [ "$FLUTTER_TEST_PROFILE" = frame-queue ]; then
                        cmp /source/flutter/lib/models/latest_frame_queue.dart lib/models/latest_frame_queue.dart
                        cmp /source/flutter/test/latest_frame_queue_test.dart test/latest_frame_queue_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = file-metadata ]; then
                        cmp /source/flutter/lib/models/file_model.dart lib/models/file_model.dart
                        cmp /source/flutter/lib/models/file_timestamp.dart lib/models/file_timestamp.dart
                        cmp /source/flutter/lib/desktop/pages/file_manager_page.dart lib/desktop/pages/file_manager_page.dart
                        cmp /source/flutter/test_probes/file_metadata_cases.dart.inc test_probes/file_metadata_cases.dart.inc
                    elif [ "$FLUTTER_TEST_PROFILE" = help-button ]; then
                        python3 -B -I -S /source/scripts/prepare-help-button-probe.py /source /work/project verify
                    elif [ "$FLUTTER_TEST_PROFILE" = menu-button ]; then
                        python3 -B -I -S /source/scripts/prepare-help-button-probe.py /source /work/project verify
                        python3 -B -I -S /source/scripts/prepare-toolbar-button-probe.py /source /work/project verify
                        python3 -B -I -S /source/scripts/prepare-connection-menu-probe.py /source /work/project verify
                        python3 -B -I -S /source/scripts/prepare-file-menu-probe.py /source /work/project verify
                        cmp /source/flutter/lib/desktop/widgets/menu_button.dart lib/desktop/widgets/menu_button.dart
                        cmp /source/flutter/test/menu_button_test.dart test/menu_button_test.dart
                        cmp /source/flutter/lib/common/widgets/popup_menu_position.dart lib/common/widgets/popup_menu_position.dart
                        cmp /source/flutter/lib/desktop/widgets/material_mod_popup_menu.dart lib/desktop/widgets/material_mod_popup_menu.dart
                        cmp /source/flutter/test/popup_menu_position_test.dart test/popup_menu_position_test.dart
                        cmp /source/flutter/lib/desktop/widgets/button.dart lib/desktop/widgets/button.dart
                        cmp /source/flutter/lib/common.dart lib/common.dart
                        cmp /source/flutter/test_probes/fixed_width_button_cases.dart.inc test_probes/fixed_width_button_cases.dart.inc
                    elif [ "$FLUTTER_TEST_PROFILE" = draggable-divider ]; then
                        cmp /source/flutter/lib/desktop/widgets/dragable_divider.dart lib/desktop/widgets/dragable_divider.dart
                        cmp /source/flutter/test/draggable_divider_test.dart test/draggable_divider_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = hold-drag ]; then
                        cmp /source/flutter/lib/common/widgets/gestures.dart lib/common/widgets/gestures.dart
                        cmp /source/flutter/test/hold_tap_move_test.dart test/hold_tap_move_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = locales ]; then
                        cmp /source/flutter/lib/common/locales.dart lib/common/locales.dart
                        cmp /source/flutter/test/locales_test.dart test/locales_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = path-labels ]; then
                        cmp /source/flutter/lib/common/widgets/start_ellipsis_text.dart lib/common/widgets/start_ellipsis_text.dart
                        cmp /source/flutter/test/start_ellipsis_text_test.dart test/start_ellipsis_text_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = setting-checkbox ]; then
                        cmp /source/flutter/lib/common/widgets/setting_checkbox.dart lib/common/widgets/setting_checkbox.dart
                        cmp /source/flutter/lib/common/widgets/setting_boolean.dart lib/common/widgets/setting_boolean.dart
                        cmp /source/flutter/test/setting_checkbox_test.dart test/setting_checkbox_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = list-search ]; then
                        cmp /source/flutter/lib/desktop/widgets/list_search_action_listener.dart lib/desktop/widgets/list_search_action_listener.dart
                        cmp /source/flutter/test/list_search_action_listener_test.dart test/list_search_action_listener_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = credential-badge ]; then
                        cmp /source/flutter/lib/common/widgets/peer_credential_badge.dart lib/common/widgets/peer_credential_badge.dart
                        cmp /source/flutter/test/peer_credential_badge_test.dart test/peer_credential_badge_test.dart
                        cmp /source/flutter/test/peer_credential_badge_accessibility_test.dart test/peer_credential_badge_accessibility_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = peer-search ]; then
                        python3 -B -I -S /source/scripts/prepare-peer-search-probe.py verify
                    elif [ "$FLUTTER_TEST_PROFILE" = tab-selection ]; then
                        python3 -B -I -S /source/scripts/prepare-tab-selection-probe.py verify
                    elif [ "$FLUTTER_TEST_PROFILE" = status-refresh ]; then
                        python3 -B -I -S /source/scripts/prepare-listener-status-probe.py verify
                        cmp /source/flutter/lib/models/server_status_refresh_loop.dart lib/models/server_status_refresh_loop.dart
                        cmp /source/flutter/test/server_status_refresh_loop_test.dart test/server_status_refresh_loop_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = share-rdp ]; then
                        cmp /source/flutter/lib/models/share_rdp_change_lifecycle.dart lib/models/share_rdp_change_lifecycle.dart
                        cmp /source/flutter/test/share_rdp_change_lifecycle_test.dart test/share_rdp_change_lifecycle_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = password-fields ]; then
                        python3 -B -I -S /source/scripts/prepare-password-focus-probe.py verify
                        cmp /source/flutter/lib/common/widgets/password_text_field.dart lib/common/widgets/password_text_field.dart
                        cmp /source/flutter/test/password_text_field_test.dart test/password_text_field_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = cm-duration ]; then
                        : # Exact source verification already ran before result validation.
                    elif [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
                        diff -r /source/flutter/third_party/desktop_multi_window third_party/desktop_multi_window
                        cmp /source/flutter/test/desktop_window_dispatch_test.dart test/desktop_window_dispatch_test.dart
                    elif [[ "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme ]]; then
                        python3 -B -I -S /source/scripts/prepare-settings-navigation-probe.py verify
                    elif [ "$FLUTTER_TEST_PROFILE" = terminal-output ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/lib/models/terminal_model.dart lib/models/terminal_model.dart
                        cmp /source/flutter/lib/models/terminal_output_decoder.dart lib/models/terminal_output_decoder.dart
                        cmp /source/flutter/test/terminal_output_decoder_test.dart test/terminal_output_decoder_test.dart
                        cmp /source/flutter/test/terminal_model_lifecycle_test.dart test/terminal_model_lifecycle_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = modifier-release ]; then
                        python3 -B -I -S /source/scripts/prepare-relative-mouse-probe.py verify
                        cmp /source/flutter/test/input_modifier_release_test.dart test/input_modifier_release_test.dart
                        cmp /source/flutter/test/input_mouse_buttons_test.dart test/input_mouse_buttons_test.dart
                        cmp /source/flutter/test/trackpad_fling_test.dart test/trackpad_fling_test.dart
                        cmp /source/flutter/test/input_side_buttons_test.dart test/input_side_buttons_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test/setting_option_mutation_test.dart test/setting_option_mutation_test.dart
                        cmp /source/flutter/test/combo_box_layout_test.dart test/combo_box_layout_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test/setting_option_mutation_test.dart test/setting_option_mutation_test.dart
                        cmp /source/flutter/test/quality_monitor_test.dart test/quality_monitor_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = auto-disconnect ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test/auto_disconnect_timeout_dialog_test.dart test/auto_disconnect_timeout_dialog_test.dart
                        cmp /source/flutter/test/auto_disconnect_timeout_field_test.dart test/auto_disconnect_timeout_field_test.dart
                        cmp /source/flutter/test/setting_option_mutation_test.dart test/setting_option_mutation_test.dart
                        cmp /source/flutter/test/keyboard_layout_type_chooser_test.dart test/keyboard_layout_type_chooser_test.dart
                        cmp /source/flutter/test/trackpad_speed_dialog_test.dart test/trackpad_speed_dialog_test.dart
                        cmp /source/flutter/test/input_keyboard_mode_test.dart test/input_keyboard_mode_test.dart
                        cmp /source/flutter/test/custom_scale_controls_test.dart test/custom_scale_controls_test.dart
                        cmp /source/flutter/test/scroll_preferences_test.dart test/scroll_preferences_test.dart
                        cmp /source/flutter/test/reverse_mouse_wheel_test.dart test/reverse_mouse_wheel_test.dart
                        cmp /source/flutter/test/two_finger_tap_test.dart test/two_finger_tap_test.dart
                        cmp /source/flutter/test/custom_touch_gestures_test.dart test/custom_touch_gestures_test.dart
                        cmp /source/flutter/test/hold_tap_move_test.dart test/hold_tap_move_test.dart
                        cmp /source/flutter/test/owned_image_paint_test.dart test/owned_image_paint_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = directory-ordering ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test_probes/file_navigation_ordering_test.dart test_probes/file_navigation_ordering_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        for relative in "${tests[@]}"; do
                            cmp "/source/flutter/$relative" "$relative"
                        done
                    elif [ "$FLUTTER_TEST_PROFILE" = peer-data ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test/peer_model_test.dart test/peer_model_test.dart
                        cmp /source/flutter/test/global_event_dispatcher_test.dart test/global_event_dispatcher_test.dart
                        cmp /source/flutter/test/peer_decode_test.dart test/peer_decode_test.dart
                        cmp /source/flutter/test/chat_history_test.dart test/chat_history_test.dart
                        cmp /source/flutter/test/peer_tab_cache_test.dart test/peer_tab_cache_test.dart
                        cmp /source/flutter/test/autocomplete_peer_tile_test.dart test/autocomplete_peer_tile_test.dart
                        cmp /source/flutter/test/all_peers_loader_test.dart test/all_peers_loader_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = file-columns ]; then
                        python3 -B -I -S /source/scripts/prepare-file-columns-probe.py verify
                    elif [ "$FLUTTER_TEST_PROFILE" = file-search ]; then
                        python3 -B -I -S /source/scripts/prepare-file-search-probe.py verify
                    elif [ "$FLUTTER_TEST_PROFILE" = screenshot-save ]; then
                        python3 -B -I -S /source/scripts/prepare-screenshot-save-probe.py verify
                    elif [ "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes ]; then
                        python3 -B -I -S /source/scripts/prepare-clipboard-keystrokes-probe.py verify
                    elif [ "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons ]; then
                        python3 -B -I -S /source/scripts/prepare-virtual-mouse-probe.py verify
                    elif [ "$FLUTTER_TEST_PROFILE" = virtual-joystick ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test/virtual_joystick_test.dart test/virtual_joystick_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = floating-position ]; then
                        python3 -B -I -S /source/scripts/prepare-window-position-probe.py verify
                        cmp /source/flutter/test/draggable_position_test.dart test/draggable_position_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = restart-dialog ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test/remote_restart_dialog_test.dart test/remote_restart_dialog_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = custom-scale ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test/custom_scale_controls_test.dart test/custom_scale_controls_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = trackpad-speed ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test/trackpad_speed_accessibility_test.dart test/trackpad_speed_accessibility_test.dart
                        cmp /source/flutter/test/trackpad_speed_dialog_test.dart test/trackpad_speed_dialog_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
                        python3 -B -I -S /source/scripts/prepare-cm-audio-probe.py verify
                        cmp /source/flutter/test/audio_input_selection_test.dart test/audio_input_selection_test.dart
                        cmp /source/flutter/test/setting_option_mutation_test.dart test/setting_option_mutation_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = reconnect ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test/reconnect_backoff_test.dart test/reconnect_backoff_test.dart
                        cmp /source/flutter/test/reconnect_schedule_authority_test.dart test/reconnect_schedule_authority_test.dart
                    elif [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        cmp /source/flutter/test/file_progress_test.dart test/file_progress_test.dart
                    elif [[ "$FLUTTER_TEST_PROFILE" = credential-dialog || "$FLUTTER_TEST_PROFILE" = connect-password ]]; then
                        diff -r --exclude=generated_bridge.dart \
                            --exclude=generated_bridge.freezed.dart /source/flutter/lib lib
                        for relative in \
                            lib/common/widgets/connect_password_dialog.dart \
                            lib/common/widgets/dialog.dart \
                            lib/common/widgets/permanent_password_dialog.dart \
                            lib/common/widgets/password_text_field.dart \
                            "${tests[@]}"; do
                            cmp "/source/flutter/$relative" "$relative"
                        done
                    else
                        cmp /source/flutter/lib/common/formatter/direct_address.dart lib/common/formatter/direct_address.dart
                        cmp /source/flutter/lib/common/formatter/port_number.dart lib/common/formatter/port_number.dart
                        cmp /source/flutter/lib/common/widgets/rdp_port_field.dart lib/common/widgets/rdp_port_field.dart
                        cmp /source/flutter/test/address_validator_test.dart test/address_validator_test.dart
                        cmp /source/flutter/test/fixtures/direct_address.json test/fixtures/direct_address.json
                    fi
                    if [ "$FLUTTER_BRIDGE_REQUIRED" -eq 0 ]; then
                        [ ! -e /work/toolchain/rustinstall ]
                        [ ! -e /work/toolchain/flutter_rust_bridge_codegen ]
                        [ ! -e /inputs/rust.tar.xz ]
                        [ ! -e /inputs/llvm.tar.xz ]
                        [ ! -e /online/cargo-vendor ]
                        [ ! -e lib/generated_bridge.dart ]
                    fi
                fi
            '
    )"
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'focused Flutter-test container ID is malformed'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.Config.User}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{.HostConfig.ShmSize}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}' \
        "$CONTAINER_ID")"
    [ "$inspect" = \
      "none|true|1000:1000|$memory_bytes|$memory_bytes|4000000000|2048|1073741824|[\"ALL\"]|[\"no-new-privileges\",\"apparmor=docker-default\"]" ] \
        || fail "focused Flutter-test container authority differs: $inspect"
    namespace_inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.UTSMode}}|{{.HostConfig.CgroupnsMode}}|{{json .HostConfig.Devices}}|{{json .HostConfig.PortBindings}}' \
        "$CONTAINER_ID")"
    [ "$namespace_inspect" = 'false||private||private|[]|{}' ] \
        || fail "focused Flutter-test container namespace/device/port authority differs: $namespace_inspect"
    source_authority="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{range .Mounts}}{{if eq .Destination "/source"}}{{.Source}}|{{.Type}}|{{.RW}}{{end}}{{end}}' \
        "$CONTAINER_ID")"
    [ "$source_authority" = "$source_root|bind|$source_writable" ] \
        || fail 'focused Flutter-test source mount authority differs'
    if [ "$FLUTTER_TEST_PROFILE" = frame-queue ]; then
        printf 'FLUTTER_FRAME_QUEUE_STAGE=run-production-queue-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = direct-address ]; then
        printf 'FLUTTER_DIRECT_ADDRESS_STAGE=run-production-validator-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = file-metadata ]; then
        printf 'FLUTTER_FILE_METADATA_STAGE=run-production-metadata-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = help-button ]; then
        printf 'FLUTTER_HELP_BUTTON_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = menu-button ]; then
        printf 'FLUTTER_MENU_BUTTON_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = hold-drag ]; then
        printf 'FLUTTER_HOLD_DRAG_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = locales ]; then
        printf 'FLUTTER_LOCALE_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = path-labels ]; then
        printf 'FLUTTER_PATH_LABEL_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = setting-checkbox ]; then
        printf 'FLUTTER_SETTING_CHECKBOX_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = draggable-divider ]; then
        printf 'FLUTTER_DRAGGABLE_DIVIDER_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = list-search ]; then
        printf 'FLUTTER_LIST_SEARCH_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = credential-badge ]; then
        printf 'FLUTTER_CREDENTIAL_BADGE_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = peer-search ]; then
        printf 'FLUTTER_PEER_SEARCH_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = tab-selection ]; then
        printf 'FLUTTER_TAB_SELECTION_STAGE=run-production-widget-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = connection-page ]; then
        printf 'FLUTTER_CONNECTION_PAGE_STAGE=run-production-page-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = status-refresh ]; then
        printf 'FLUTTER_STATUS_REFRESH_STAGE=run-production-lifecycle-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = share-rdp ]; then
        printf 'FLUTTER_SHARE_RDP_STAGE=run-production-lifecycle-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = password-fields ]; then
        printf 'FLUTTER_PASSWORD_FIELD_STAGE=run-production-input-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
        printf 'FLUTTER_WINDOW_DISPATCH_STAGE=run-production-dispatch-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = modifier-release ]; then
        printf 'FLUTTER_MODIFIER_RELEASE_STAGE=run-production-modifier-release-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
        printf 'FLUTTER_COMBO_BOX_STAGE=run-production-combo-box-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
        printf 'FLUTTER_IMAGE_QUALITY_STAGE=run-production-image-quality-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = auto-disconnect ]; then
        printf 'FLUTTER_AUTO_DISCONNECT_STAGE=run-production-auto-disconnect-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = directory-ordering ]; then
        printf 'FLUTTER_DIRECTORY_ORDERING_STAGE=run-production-directory-ordering-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
        printf 'FLUTTER_FILE_NAVIGATION_STAGE=run-production-file-navigation-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = peer-data ]; then
        printf 'FLUTTER_PEER_DATA_STAGE=run-production-peer-decode-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = file-columns ]; then
        printf 'FLUTTER_FILE_COLUMNS_STAGE=run-production-file-columns-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = file-search ]; then
        printf 'FLUTTER_FILE_SEARCH_STAGE=run-production-file-search-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = screenshot-save ]; then
        printf 'FLUTTER_SCREENSHOT_SAVE_STAGE=run-production-screenshot-save-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes ]; then
        printf 'FLUTTER_CLIPBOARD_KEYSTROKES_STAGE=run-production-clipboard-keystrokes-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons ]; then
        printf 'FLUTTER_VIRTUAL_MOUSE_BUTTONS_STAGE=run-production-virtual-mouse-buttons-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = virtual-joystick ]; then
        printf 'FLUTTER_VIRTUAL_JOYSTICK_STAGE=run-production-virtual-joystick-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = floating-position ]; then
        printf 'FLUTTER_FLOATING_POSITION_STAGE=run-production-floating-position-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = restart-dialog ]; then
        printf 'FLUTTER_RESTART_DIALOG_STAGE=run-production-restart-dialog-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = custom-scale ]; then
        printf 'FLUTTER_CUSTOM_SCALE_STAGE=run-production-custom-scale-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = trackpad-speed ]; then
        printf 'FLUTTER_TRACKPAD_SPEED_STAGE=run-production-trackpad-speed-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
        printf 'FLUTTER_AUDIO_INPUT_STAGE=run-production-audio-input-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = reconnect ]; then
        printf 'FLUTTER_RECONNECT_STAGE=run-production-reconnect-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
        printf 'FLUTTER_FILE_PROGRESS_STAGE=run-production-file-progress-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = connect-password ]; then
        printf 'FLUTTER_CONNECT_PASSWORD_STAGE=run-production-connect-password-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
        printf 'FLUTTER_CREDENTIAL_DIALOG_STAGE=run-production-dialog-tests\n'
    elif [[ "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme ]]; then
        printf 'FLUTTER_SETTINGS_NAVIGATION_STAGE=run-rendered-settings-tests\n'
    elif [ "$FLUTTER_TEST_PROFILE" = terminal-output ]; then
        printf 'FLUTTER_TERMINAL_OUTPUT_STAGE=run-production-terminal-tests\n'
    fi
    if [[ "$FLUTTER_TEST_PROFILE" = file-navigation || "$FLUTTER_TEST_PROFILE" = auto-disconnect || "$FLUTTER_TEST_PROFILE" = combo-box || "$FLUTTER_TEST_PROFILE" = image-quality || "$FLUTTER_TEST_PROFILE" = file-progress ]]; then
        local -a flutter_start_status
        if "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" 2>&1 \
            | tee "$output" \
            | while IFS= read -r progress_line; do
                if [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
                    case "$progress_line" in
                        FLUTTER_FILE_PROGRESS_STAGE=*) printf '%s\n' "$progress_line" || exit 1 ;;
                        FLUTTER_*) ;; # Success receipts are published once after final validation.
                        *) printf '%s\n' "$progress_line" || exit 1 ;;
                    esac
                    continue
                fi
                case "$progress_line" in
                    FLUTTER_FILE_NAVIGATION_STAGE=*|FLUTTER_AUTO_DISCONNECT_STAGE=*|FLUTTER_IMAGE_QUALITY_STAGE=*|FLUTTER_COMBO_BOX_STAGE=*)
                        printf '%s\n' "$progress_line" || exit 1 ;;
                esac
              done; then
            flutter_start_status=("${PIPESTATUS[@]}")
        else
            flutter_start_status=("${PIPESTATUS[@]}")
        fi
        [ "${flutter_start_status[1]}" -eq 0 ] && [ "${flutter_start_status[2]}" -eq 0 ] \
            || fail 'cannot retain Flutter-test output and stage progress'
        container_status=${flutter_start_status[0]}
    else
        "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" \
            >"$output" 2>&1 || container_status=$?
    fi
    if [ "$container_status" -ne 0 ]; then
        [ "$FLUTTER_TEST_PROFILE" = file-progress ] || tail -c 6291456 "$output" >&2
        fail "focused Flutter model tests exited with status $container_status"
    fi
    [ "$(stat -c '%s' -- "$output")" -le 4194304 ] \
        || fail 'focused Flutter-test output exceeds its bound'
    if [ "$bridge_required" -eq 1 ]; then
        [ "$(grep -Ec '^FLUTTER_DEVICE_ID_EXPORT=absent generated=4 rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} dart_sha256=[0-9a-f]{64} freezed_sha256=[0-9a-f]{64}$' "$output")" -eq 1 ] \
            || fail 'fresh device-ID export absence receipt differs'
        grep -E '^FLUTTER_DEVICE_ID_EXPORT=' "$output"
    fi
    tools_freshness_line="$(grep -Fx \
        "FLUTTER_TOOLS_OFFLINE_FRESHNESS=pass version=$FLUTTER_VERSION lock=$SHA256_FLUTTER_TOOLS_LOCK implicit_pub=prevented" \
        "$output")" \
        || { tail -n 240 "$output" >&2; fail 'Flutter-tools offline-freshness receipt is absent'; }
    [ "$(grep -Fc 'FLUTTER_TOOLS_OFFLINE_FRESHNESS=' "$output")" -eq 1 ] \
        || fail 'Flutter-tools offline-freshness receipt is duplicated'
    [ "$(grep -Fxc 'FLUTTER_TEST_RESULT_PARSER=pass tests=4' "$output")" -eq 1 ] \
        || fail 'Flutter-test result parser regression receipt differs'
    result_line="$(grep -Fx "$result_prefix=pass $expected_result" "$output")" \
        || { tail -n 240 "$output" >&2; fail 'focused Flutter-test success summary is absent'; }
    [ "$(grep -Fc "$result_prefix=" "$output")" -eq 1 ] \
        || fail 'focused Flutter-test result summary is duplicated'
    if [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
        [ "$(grep -Fxc 'FLUTTER_PEER_METADATA_BRIDGE=pass retired_loader=absent dart=fresh rust=fresh' "$output")" -eq 1 ] \
            || fail 'fresh peer-metadata bridge absence receipt differs'
        [ "$(grep -Fxc 'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh' "$output")" -eq 1 ] \
            || fail 'fresh direct-password bridge absence receipt differs'
    fi
    [ "$("$CLIENT" --host "unix://$SOCK" inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
        || fail 'focused Flutter-test container did not exit cleanly'
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    "$CLIENT" --host "unix://$SOCK" image rm "$DEB_BUILDER_CONFIG_ID" >/dev/null
    [ "$(sha256sum "$FLUTTER_SOURCE_ARCHIVE" | awk '{ print $1 }')" = \
      "$source_archive_sha" ] \
        || fail 'focused Flutter-test source archive changed during execution'
    if [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
        printf 'FLUTTER_FILE_NAVIGATION_STAGE=verify-pub-postcondition\n'
    fi
    post_pub_receipt="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin HOME=/nonexistent LC_ALL=C \
            python3 -I -S "$pub_validator" \
                check-complete --online "$inputs" --uid 1000 --gid 1000
    )" || fail 'sealed Pub-cache postcondition validation failed'
    [ "$post_pub_receipt" = "$pub_receipt" ] \
        || fail 'sealed Pub-cache closure changed during execution'
    stop_docker_authority
    umount "$sealed_root" || fail 'cannot retire the sealed focused-test input mount'
    SEALED_INPUTS_MOUNTED=0
    printf '%s\n' "$tools_freshness_line"
    printf 'FLUTTER_TEST_RESULT_PARSER=pass tests=4\n'
    printf '%s\n' "$result_line"
    if [[ "$FLUTTER_TEST_PROFILE" = file-progress || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = audio-input ]]; then
        local resource_prefix=FLUTTER_FILE_PROGRESS
        [ "$FLUTTER_TEST_PROFILE" != peer-search ] || resource_prefix=FLUTTER_PEER_SEARCH
        [ "$FLUTTER_TEST_PROFILE" != audio-input ] || resource_prefix=FLUTTER_AUDIO_INPUT
        [ "$(grep -Ec "^${resource_prefix}_MEMORY=observed limit=1879048192 peak=[0-9]+ oom=0 oom_kill=0$" "$output")" -eq 1 ] \
            || fail 'native-widget memory observation differs'
        grep -E "^${resource_prefix}_MEMORY=" "$output"
        grep -Fx 'FLUTTER_DIALOG_TOOLCHAIN=pass components=rustc,cargo,rust-std,rustfmt installer=retired' "$output"
        grep -Fx "${resource_prefix}_SDK=pass android=omitted web=omitted pub_preload=omitted" "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
        grep -E '^\{' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
        grep -E '^\{' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
        [ "$(grep -Ec '^CM_AUDIO_SOURCE=(prepare|verify) panel=[0-9a-f]{64} tests=[0-9a-f]{64} panel_copy=exact native_binding=double$' "$output")" -eq 2 ] \
            || fail 'CM audio source receipts differ'
        grep -E '^CM_AUDIO_SOURCE=' "$output"
    fi
    if [[ "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme ]]; then
        [ "$(grep -Ec '^SETTINGS_NAVIGATION_SOURCE=(prepare|verify) page=[0-9a-f]{64} tests=[0-9a-f]{64} page_copy=exact native_binding=double parent=double platform=double$' "$output")" -eq 2 ] \
            || fail 'settings navigation source receipts differ'
        grep -E '^(SETTINGS_NAVIGATION_SOURCE=|\{)' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = modifier-release ]; then
        [ "$(grep -Ec '^RELATIVE_MOUSE_SOURCE=(prepare|verify) model=[0-9a-f]{64} tests=[0-9a-f]{64} model_copy=exact native_binding=double window_channel=double$' "$output")" -eq 2 ] \
            || fail 'relative mouse source receipts differ'
        grep -E '^(RELATIVE_MOUSE_SOURCE=|\{)' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
        for native_receipt in \
            'LINUX_WINDOW_CHANNEL_BEFORE=observed cases=8 failed=8' \
            'LINUX_WINDOW_CHANNEL_CURRENT=pass cases=8' \
            'LINUX_WINDOW_VALUE_OWNERSHIP=pass observer=asan-free-stack paths=3 maps=135 values=405 before_retired=0 current_retired=405 controls=2' \
            'LINUX_WINDOW_CHANNEL_SCOPE=component codec=flutter-3.47.9 messenger=controlled windows=unexecuted'; do
            [ "$(grep -Fxc "$native_receipt" "$output")" -eq 1 ] \
                || fail 'native window-channel result differs'
            printf '%s\n' "$native_receipt"
        done
        [ "$(grep -Ec '^LINUX_WINDOW_CHANNEL_ARTIFACTS=pass before=[0-9a-f]{64} current=[0-9a-f]{64} flutter=[0-9a-f]{64} unchanged=before-after$' "$output")" -eq 1 ] \
            || fail 'native window-channel artifact binding differs'
        grep -E '^LINUX_WINDOW_CHANNEL_ARTIFACTS=|^WINDOW_CHANNEL_CASE=|^WINDOW_VALUE_' "$output"
    fi
    if [[ "$FLUTTER_TEST_PROFILE" = file-search || "$FLUTTER_TEST_PROFILE" = file-columns || "$FLUTTER_TEST_PROFILE" = screenshot-save || "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes || "$FLUTTER_TEST_PROFILE" = floating-position || "$FLUTTER_TEST_PROFILE" = virtual-joystick || "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons || "$FLUTTER_TEST_PROFILE" = restart-dialog || "$FLUTTER_TEST_PROFILE" = custom-scale || "$FLUTTER_TEST_PROFILE" = trackpad-speed || "$FLUTTER_TEST_PROFILE" = audio-input || "$FLUTTER_TEST_PROFILE" = reconnect || "$FLUTTER_TEST_PROFILE" = connection-page || "$FLUTTER_TEST_PROFILE" = status-refresh || "$FLUTTER_TEST_PROFILE" = credential-badge || "$FLUTTER_TEST_PROFILE" = peer-search || "$FLUTTER_TEST_PROFILE" = tab-selection || "$FLUTTER_TEST_PROFILE" = draggable-divider || "$FLUTTER_TEST_PROFILE" = hold-drag || "$FLUTTER_TEST_PROFILE" = locales || "$FLUTTER_TEST_PROFILE" = path-labels || "$FLUTTER_TEST_PROFILE" = setting-checkbox || "$FLUTTER_TEST_PROFILE" = list-search ]]; then
        grep -E '^\{.*"type":"(start|suite|testStart|testDone|done)"' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = cm-duration ]; then
        [ "$(grep -Ec '^CM_DURATION_SOURCE=(prepare|verify) page=[0-9a-f]{64} model=[0-9a-f]{64} tests=[0-9a-f]{64} source_copy=exact native_binding=double$' "$output")" -eq 2 ] \
            || fail 'CM duration source receipts differ'
        grep -E '^(CM_DURATION_SOURCE=|\{)' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = connect-password ]; then
        grep -F 'CONNECT_PASSWORD_EXACT ' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = connection-page ]; then
        grep -E '^CONNECTION_PAGE_SOURCE=' "$output"
        grep -E '^MOBILE_NAVIGATION_SOURCE=' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = direct-address ]; then
        grep -E '^(ADDRESS_RESTORE_|RDP_PORT_SOURCE=|\{)' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = help-button ]; then
        grep -E '^(HELP_BUTTON_|\{)' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = menu-button ]; then
        grep -E '^(HELP_BUTTON_|TOOLBAR_BUTTON_|CONNECTION_MENU_|FILE_MENU_|POPUP_MENU_SOURCE=|\{)' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = password-fields ]; then
        grep -E '^(PASSWORD_FOCUS_|\{)' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
        grep -E 'FILE_NUMERIC_SORT |FILE_SORT_ENTRIES ' "$output"
    fi
    if [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
        printf 'FLUTTER_PEER_METADATA_BRIDGE=pass retired_loader=absent dart=fresh rust=fresh\n'
        printf 'DIRECT_PASSWORD_GENERATED=pass retired_flag=absent dart=fresh rust=fresh\n'
    fi
    if [ "$FLUTTER_TEST_PROFILE" = frame-queue ]; then
        queue_sha256="$(sha256sum "$source_root/flutter/lib/models/latest_frame_queue.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/latest_frame_queue_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_FRAME_QUEUE_TESTS_VM=pass commit=%s tree=%s suites=1 tests=26 flutter='"$FLUTTER_VERSION"' queue=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-queue-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$queue_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = direct-address ]; then
        address_sha256="$(sha256sum "$source_root/flutter/lib/common/formatter/direct_address.dart" | awk '{print $1}')"
        port_formatter_sha256="$(sha256sum "$source_root/flutter/lib/common/formatter/port_number.dart" | awk '{print $1}')"
        rdp_field_sha256="$(sha256sum "$source_root/flutter/lib/common/widgets/rdp_port_field.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/address_validator_test.dart" | awk '{print $1}')"
        vectors_sha256="$(sha256sum "$source_root/flutter/test/fixtures/direct_address.json" | awk '{print $1}')"
        printf 'FLUTTER_DIRECT_ADDRESS_TESTS_VM=pass commit=%s tree=%s suites=2 tests=45 flutter='"$FLUTTER_VERSION"' validator=%s port_formatter=%s rdp_field=%s tests_source=%s vectors=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-address-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$address_sha256" "$port_formatter_sha256" "$rdp_field_sha256" "$tests_sha256" "$vectors_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = file-metadata ]; then
        printf 'FLUTTER_FILE_METADATA_TESTS_VM=pass commit=%s tree=%s suites=1 tests=16 flutter='"$FLUTTER_VERSION"' bridge=absent source=readonly network=none cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE"
    elif [ "$FLUTTER_TEST_PROFILE" = keyboard-layout ]; then
        printf 'FLUTTER_KEYBOARD_LAYOUT_TESTS_VM=pass commit=%s tree=%s suites=1 tests=7 flutter='"$FLUTTER_VERSION"' bridge=absent source=readonly network=none cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE"
    elif [ "$FLUTTER_TEST_PROFILE" = help-button ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/desktop/widgets/button.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test_probes/fixed_width_button_layout_cases.dart.inc" | awk '{print $1}')"
        printf 'FLUTTER_HELP_BUTTON_TESTS_VM=pass commit=%s tree=%s suites=2 tests=14 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-help-button-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = menu-button ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/desktop/widgets/menu_button.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/menu_button_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_MENU_BUTTON_TESTS_VM=pass commit=%s tree=%s suites=6 tests=61 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-menu-button-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = draggable-divider ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/desktop/widgets/dragable_divider.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/draggable_divider_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_DRAGGABLE_DIVIDER_TESTS_VM=pass commit=%s tree=%s suites=1 tests=22 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-draggable-divider-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = hold-drag ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/common/widgets/gestures.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/hold_tap_move_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_HOLD_DRAG_TESTS_VM=pass commit=%s tree=%s suites=1 tests=17 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-hold-drag-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = locales ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/common/locales.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/locales_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_LOCALE_TESTS_VM=pass commit=%s tree=%s suites=1 tests=16 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-locale-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = path-labels ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/common/widgets/start_ellipsis_text.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/start_ellipsis_text_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_PATH_LABEL_TESTS_VM=pass commit=%s tree=%s suites=1 tests=16 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-path-label-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = setting-checkbox ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/common/widgets/setting_checkbox.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/setting_checkbox_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_SETTING_CHECKBOX_TESTS_VM=pass commit=%s tree=%s suites=1 tests=8 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-setting-checkbox-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = list-search ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/desktop/widgets/list_search_action_listener.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/list_search_action_listener_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_LIST_SEARCH_TESTS_VM=pass commit=%s tree=%s suites=1 tests=11 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-list-search-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = credential-badge ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/common/widgets/peer_credential_badge.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/peer_credential_badge_accessibility_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_CREDENTIAL_BADGE_TESTS_VM=pass commit=%s tree=%s suites=2 tests=14 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-credential-badge-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = peer-search ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/common/widgets/peer_tab_page.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test_probes/peer_search_cases.dart.inc" | awk '{print $1}')"
        printf 'FLUTTER_PEER_SEARCH_TESTS_VM=pass commit=%s tree=%s suites=1 tests=36 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=peer-page-construction-and-rendered-search-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = tab-selection ]; then
        local widget_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/desktop/widgets/tabbar_widget.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test_probes/tab_selection_cases.dart.inc" | awk '{print $1}')"
        printf 'FLUTTER_TAB_SELECTION_TESTS_VM=pass commit=%s tree=%s suites=2 tests=31 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-tab-selection-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$widget_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = connection-page ]; then
        local widget_sha256 widget_tests_sha256
        widget_sha256="$(sha256sum "$source_root/flutter/lib/desktop/pages/connection_page.dart" | awk '{print $1}')"
        widget_tests_sha256="$(sha256sum "$source_root/flutter/test_probes/connection_page_cases.dart.inc" | awk '{print $1}')"
        printf 'FLUTTER_CONNECTION_PAGE_TESTS_VM=pass commit=%s tree=%s suites=2 tests=18 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s source=readonly network=none cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$widget_sha256" "$widget_tests_sha256"
    elif [ "$FLUTTER_TEST_PROFILE" = status-refresh ]; then
        local lifecycle_sha256 widget_sha256 widget_tests_sha256
        lifecycle_sha256="$(sha256sum "$source_root/flutter/lib/models/server_status_refresh_loop.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/server_status_refresh_loop_test.dart" | awk '{print $1}')"
        widget_sha256="$(sha256sum "$source_root/flutter/lib/desktop/pages/connection_page.dart" | awk '{print $1}')"
        widget_tests_sha256="$(sha256sum "$source_root/flutter/test_probes/listener_status_cases.dart.inc" | awk '{print $1}')"
        printf 'FLUTTER_STATUS_REFRESH_TESTS_VM=pass commit=%s tree=%s suites=2 tests=23 flutter='"$FLUTTER_VERSION"' lifecycle=%s tests_source=%s widget=%s widget_tests=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-status-refresh-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$lifecycle_sha256" "$tests_sha256" "$widget_sha256" "$widget_tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = share-rdp ]; then
        local lifecycle_sha256
        lifecycle_sha256="$(sha256sum "$source_root/flutter/lib/models/share_rdp_change_lifecycle.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/share_rdp_change_lifecycle_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_SHARE_RDP_TESTS_VM=pass commit=%s tree=%s suites=1 tests=4 flutter='"$FLUTTER_VERSION"' lifecycle=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-rdp-sharing-lifecycle-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$lifecycle_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = password-fields ]; then
        local password_sha256
        password_sha256="$(sha256sum "$source_root/flutter/lib/common/widgets/password_text_field.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/password_text_field_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_PASSWORD_FIELD_TESTS_VM=pass commit=%s tree=%s suites=3 tests=25 flutter='"$FLUTTER_VERSION"' widget=%s tests_source=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-password-field-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$password_sha256" "$tests_sha256" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = cm-duration ]; then
        printf 'FLUTTER_CM_DURATION_TESTS_VM=pass commit=%s tree=%s suites=1 tests=9 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-cm-duration-native-doubles cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [[ "$FLUTTER_TEST_PROFILE" = settings-navigation || "$FLUTTER_TEST_PROFILE" = recording-directory || "$FLUTTER_TEST_PROFILE" = settings-sidebar || "$FLUTTER_TEST_PROFILE" = mobile-build-date || "$FLUTTER_TEST_PROFILE" = desktop-theme ]]; then
        printf 'FLUTTER_SETTINGS_NAVIGATION_TESTS_VM=pass commit=%s tree=%s suites=1 tests=%s flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=rendered-settings-native-doubles cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$FLUTTER_SETTINGS_TEST_COUNT" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = terminal-output ]; then
        local decoder_sha256
        decoder_sha256="$(sha256sum "$source_root/flutter/lib/models/terminal_output_decoder.dart" | awk '{print $1}')"
        tests_sha256="$(sha256sum "$source_root/flutter/test/terminal_output_decoder_test.dart" | awk '{print $1}')"
        printf 'FLUTTER_TERMINAL_OUTPUT_TESTS_VM=pass commit=%s tree=%s suites=2 tests=37 flutter='"$FLUTTER_VERSION"' decoder=%s tests_source=%s frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-terminal-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$decoder_sha256" "$tests_sha256" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = window-dispatch ]; then
        printf 'FLUTTER_WINDOW_DISPATCH_TESTS_VM=pass commit=%s tree=%s suites=1 tests=8 flutter='"$FLUTTER_VERSION"' pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-and-linux-native-channel-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = modifier-release ]; then
        printf 'FLUTTER_MODIFIER_RELEASE_TESTS_VM=pass commit=%s tree=%s suites=5 tests=126 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-modifier-release-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = combo-box ]; then
        printf 'FLUTTER_COMBO_BOX_TESTS_VM=pass commit=%s tree=%s suites=2 tests=12 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-combo-box-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = image-quality ]; then
        printf 'FLUTTER_IMAGE_QUALITY_TESTS_VM=pass commit=%s tree=%s suites=2 tests=33 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-image-quality-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = auto-disconnect ]; then
        printf 'FLUTTER_AUTO_DISCONNECT_TESTS_VM=pass commit=%s tree=%s suites=13 tests=348 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-auto-disconnect-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = directory-ordering ]; then
        printf 'FLUTTER_DIRECTORY_ORDERING_TESTS_VM=pass commit=%s tree=%s suites=1 tests=10 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-directory-ordering-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = file-navigation ]; then
        [ "$(grep -Ec '^FLUTTER_FILE_NAVIGATION_GENERATED=pass mode=filtered-freezed seconds=[0-9]+ rust_sha256=[0-9a-f]{64} io_sha256=[0-9a-f]{64} dart_sha256=[0-9a-f]{64} freezed_sha256=[0-9a-f]{64}$' "$output")" -eq 1 ] \
            && [ "$(grep -Fc 'FLUTTER_FILE_NAVIGATION_GENERATED=' "$output")" -eq 1 ] \
            && [ "$(grep -Ec '^FLUTTER_FILE_NAVIGATION_BRIDGE_USE=pass dart_sha256=[0-9a-f]{64} freezed_sha256=[0-9a-f]{64} unchanged=before-after$' "$output")" -eq 1 ] \
            && [ "$(grep -Fc 'FLUTTER_FILE_NAVIGATION_BRIDGE_USE=' "$output")" -eq 1 ] \
            || fail 'file-navigation generated API publication or use differs'
        grep -E '^FLUTTER_FILE_NAVIGATION_(GENERATED|BRIDGE_USE)=' "$output"
        printf 'FLUTTER_FILE_NAVIGATION_TESTS_VM=pass commit=%s tree=%s suites=8 tests=132 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-file-navigation-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = peer-data ]; then
        printf 'FLUTTER_PEER_DATA_TESTS_VM=pass commit=%s tree=%s suites=7 tests=113 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-peer-decode-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = file-columns ]; then
        printf 'FLUTTER_FILE_COLUMNS_TESTS_VM=pass commit=%s tree=%s suites=1 tests=13 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-file-columns-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = file-search ]; then
        printf 'FLUTTER_FILE_SEARCH_TESTS_VM=pass commit=%s tree=%s suites=1 tests=12 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-file-search-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = screenshot-save ]; then
        printf 'FLUTTER_SCREENSHOT_SAVE_TESTS_VM=pass commit=%s tree=%s suites=1 tests=12 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-screenshot-save-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = clipboard-keystrokes ]; then
        printf 'FLUTTER_CLIPBOARD_KEYSTROKES_TESTS_VM=pass commit=%s tree=%s suites=1 tests=12 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-clipboard-keystrokes-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = virtual-mouse-buttons ]; then
        printf 'FLUTTER_VIRTUAL_MOUSE_BUTTONS_TESTS_VM=pass commit=%s tree=%s suites=1 tests=17 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-virtual-mouse-buttons-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = virtual-joystick ]; then
        printf 'FLUTTER_VIRTUAL_JOYSTICK_TESTS_VM=pass commit=%s tree=%s suites=1 tests=8 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-virtual-joystick-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = floating-position ]; then
        printf 'FLUTTER_FLOATING_POSITION_TESTS_VM=pass commit=%s tree=%s suites=2 tests=23 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-floating-position-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = restart-dialog ]; then
        printf 'FLUTTER_RESTART_DIALOG_TESTS_VM=pass commit=%s tree=%s suites=1 tests=9 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-restart-dialog-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = custom-scale ]; then
        printf 'FLUTTER_CUSTOM_SCALE_TESTS_VM=pass commit=%s tree=%s suites=1 tests=49 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-custom-scale-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = trackpad-speed ]; then
        printf 'FLUTTER_TRACKPAD_SPEED_TESTS_VM=pass commit=%s tree=%s suites=2 tests=16 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-trackpad-speed-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = audio-input ]; then
        printf 'FLUTTER_AUDIO_INPUT_TESTS_VM=pass commit=%s tree=%s suites=4 tests=49 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-audio-input-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = reconnect ]; then
        printf 'FLUTTER_RECONNECT_TESTS_VM=pass commit=%s tree=%s suites=2 tests=15 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-reconnect-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = file-progress ]; then
        printf 'FLUTTER_FILE_PROGRESS_TESTS_VM=pass commit=%s tree=%s suites=1 tests=52 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-file-progress-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = connect-password ]; then
        printf 'FLUTTER_CONNECT_PASSWORD_TESTS_VM=pass commit=%s tree=%s suites=1 tests=14 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-connect-password-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_TEST_PROFILE" = credential-dialog ]; then
        printf 'FLUTTER_CREDENTIAL_DIALOG_TESTS_VM=pass commit=%s tree=%s suites=10 tests=120 flutter='"$FLUTTER_VERSION"' frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none source=readonly root=readonly caps=none nnp=on apparmor=docker-default evidence=production-dart-credential-dialog-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    else
        printf 'FLUTTER_MODEL_TESTS_VM=pass commit=%s tree=%s suites=30 tests=%s flutter='"$FLUTTER_VERSION"' rust=1.75.0 llvm=15.0.6 frb=%s cargo_vendor=%s pub_cache=%s builder_index=%s builder_runtime=%s uid=1000 gid=1000 vm_network=none container_network=none root=readonly caps=none nnp=on apparmor=docker-default evidence=generated-bridge-model-tests cleanup=joined\n' \
            "$FLUTTER_SOURCE_COMMIT" "$FLUTTER_SOURCE_TREE" "$model_test_count" \
            "$SHA256_FLUTTER_PEER_FRB_CODEGEN" \
            "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
            "$SHA256_PUB_CACHE_CLOSURE_V1" \
            "$DEB_BUILDER_IMAGE_ID" "$DEB_BUILDER_CONFIG_ID"
    fi
}

flutter_peer_provider_docker() {
    local status=0
    setpriv --reuid=1000 --regid=1000 --clear-groups \
        /bin/bash "$ENTRY_PREFLIGHT" >/dev/null || return 1
    setpriv --reuid=1000 --regid=1000 --clear-groups \
        env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
        DOCKER_CONFIG="$CONFIG_ROOT" "$CLIENT" \
        --host "unix://$SOCK" --config "$CONFIG_ROOT" "$@" || status=$?
    setpriv --reuid=1000 --regid=1000 --clear-groups \
        /bin/bash "$ENTRY_PREFLIGHT" >/dev/null || return 1
    return "$status"
}

run_flutter_peer_presentation() {
    local sealed_root=/mnt/rustdesk-sealed-inputs
    local failure_root=/mnt/rustdesk-flutter-peer-failure
    local app_output=/mnt/rustdesk-linux-flutter-app-output
    local app_input=/mnt/rustdesk-linux-flutter-app-input
    local engine_input=/mnt/rustdesk-linux-flutter-engine-input
    local inputs=$sealed_root
    local source_root=$ROOT/flutter-peer-source
    local peer_script=$source_root/scripts/smoke-flutter-peer-presentation.sh
    local provenance=$source_root/scripts/offline-image-provenance.py
    local devcheck_archive= builder_archive= flutter_archive=$sealed_root/flutter-$FLUTTER_VERSION.tar.xz
    local pub_cache=$sealed_root/pub-cache
    local output=$ROOT/flutter-peer-presentation.out
    local source_archive_sha load_output mount_options peer_status=0 trace_abort
    local provider_build=$ROOT/flutter-peer-input-provider-build
    local provider_installed=$ROOT/flutter-peer-input-provider-installed
    local provider_copy provider_output provider_sha provider_bytes provider_source_sha inspect
    local -a peer_args=()
    local -a peer_environment=()

    [[ "$FLUTTER_PEER_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$ ]] \
        && [[ "$FLUTTER_PEER_SOURCE_TREE" =~ ^[0-9a-f]{40}$ ]] \
        && [[ "$FLUTTER_PEER_SOURCE_ARCHIVE_SHA256" =~ ^[0-9a-f]{64}$ ]] \
        || fail 'focused Flutter-peer source identity is malformed'
    [ -f "$FLUTTER_PEER_SOURCE_ARCHIVE" ] && [ ! -L "$FLUTTER_PEER_SOURCE_ARCHIVE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$FLUTTER_PEER_SOURCE_ARCHIVE")" = \
             1000:1000:400:1 ] \
        || fail 'focused Flutter-peer source archive metadata differs'
    source_archive_sha="$(sha256sum "$FLUTTER_PEER_SOURCE_ARCHIVE" | awk '{ print $1 }')"
    [ "$source_archive_sha" = "$FLUTTER_PEER_SOURCE_ARCHIVE_SHA256" ] \
        || fail 'focused Flutter-peer source archive digest differs'

    mkdir "$sealed_root"
    mount -t virtiofs -o ro,nodev,nosuid,noexec rustdesk-sealed-inputs "$sealed_root" \
        || fail 'cannot mount the sealed Flutter-peer input authority'
    SEALED_INPUTS_MOUNTED=1
    mount_options="$(findmnt -n -o OPTIONS --target "$sealed_root")" \
        || fail 'sealed Flutter-peer input mount is absent'
    case ",$mount_options," in *,ro,*) ;; *) fail 'sealed Flutter-peer inputs are writable' ;; esac
    case ",$mount_options," in *,nodev,*) ;; *) fail 'sealed Flutter-peer inputs permit devices' ;; esac
    case ",$mount_options," in *,nosuid,*) ;; *) fail 'sealed Flutter-peer inputs permit set-user-ID execution' ;; esac
    case ",$mount_options," in *,noexec,*) ;; *) fail 'sealed Flutter-peer inputs permit direct execution' ;; esac

    [ "$(stat -c '%u:%g:%a' -- "$sealed_root")" = 1000:1000:700 ] \
        || fail 'sealed Flutter-peer authority root metadata differs'
    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        mkdir "$engine_input"
        mount -t virtiofs -o ro,nodev,nosuid,noexec rustdesk-linux-flutter-engine-input "$engine_input" \
            || fail 'cannot mount the selected inert Flutter engine capsule'
        ENGINE_INPUT_MOUNTS+=("$engine_input")
        mount_options="$(findmnt -n -o OPTIONS --target "$engine_input")"
        for option in ro nodev nosuid noexec; do
            case ",$mount_options," in *,$option,*) ;; *) fail "Flutter engine input lacks $option" ;; esac
        done
        [ "$(stat -c '%u:%g:%a' -- "$engine_input")" = 1000:1000:700 ] \
            || fail 'selected Flutter engine capsule owner/mode differs'
        mkdir "$app_output"
        mount -t virtiofs -o rw,nodev,nosuid,noexec rustdesk-linux-flutter-app-output "$app_output" \
            || fail 'cannot mount the inert Linux Flutter app output authority'
        FLUTTER_APP_OUTPUT_MOUNTED=1
        mount_options="$(findmnt -n -o OPTIONS --target "$app_output")"
        for option in rw nodev nosuid noexec; do
            case ",$mount_options," in *,$option,*) ;; *) fail "Linux Flutter app output lacks $option" ;; esac
        done
        [ "$(stat -c '%u:%g:%a' -- "$app_output")" = 1000:1000:700 ] \
            && [ -z "$(find "$app_output" -mindepth 1 -print -quit)" ] \
            || fail 'Linux Flutter app output authority metadata differs'
    else
    mkdir "$app_input"
    mount -t virtiofs -o ro,nodev,nosuid,noexec rustdesk-linux-flutter-app-input "$app_input" \
        || fail 'cannot mount the inert Linux Flutter app input authority'
    FLUTTER_APP_INPUT_MOUNTED=1
    mount_options="$(findmnt -n -o OPTIONS --target "$app_input")"
    for option in ro nodev nosuid noexec; do
        case ",$mount_options," in *,$option,*) ;; *) fail "Linux Flutter app input lacks $option" ;; esac
    done
    [ "$(stat -c '%u:%g:%a' -- "$app_input")" = 1000:1000:700 ] \
        && [ "$(find "$app_input" -mindepth 1 -maxdepth 1 -printf '%f\n')" = linux-x86_64-flutter-app ] \
        || fail 'Linux Flutter app input parent authority differs'
    mkdir "$failure_root"
    mount -t virtiofs -o rw,nodev,nosuid,noexec \
        rustdesk-flutter-failure-output "$failure_root" \
        || fail 'cannot mount the bounded Flutter peer failure-output authority'
    FLUTTER_PEER_FAILURE_MOUNTED=1
    mount_options="$(findmnt -n -o OPTIONS --target "$failure_root")" \
        || fail 'Flutter peer failure-output mount is absent'
    case ",$mount_options," in *,rw,*) ;; *) fail 'Flutter peer failure-output authority is not writable' ;; esac
    case ",$mount_options," in *,nodev,*) ;; *) fail 'Flutter peer failure-output authority permits devices' ;; esac
    case ",$mount_options," in *,nosuid,*) ;; *) fail 'Flutter peer failure-output authority permits set-user-ID execution' ;; esac
    case ",$mount_options," in *,noexec,*) ;; *) fail 'Flutter peer failure-output authority permits direct execution' ;; esac
    [ "$(stat -c '%u:%g:%a' -- "$failure_root")" = 1000:1000:700 ] \
        && [ -z "$(find "$failure_root" -mindepth 1 -print -quit)" ] \
        || fail 'Flutter peer failure-output authority metadata differs'
    printf '/diagnostic/core.%%p\n' > /proc/sys/kernel/core_pattern \
        || fail 'cannot establish the VM-local bounded Flutter core pattern'
    [ "$(cat /proc/sys/kernel/core_pattern)" = '/diagnostic/core.%p' ] \
        || fail 'VM-local Flutter core pattern differs'
    peer_environment=("RUSTDESK_FAILURE_ARTIFACT_DIR=$failure_root")
    fi
    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        [ "$(stat -c '%u:%g:%a:%h:%s' -- "$flutter_archive")" = \
          "1000:1000:400:1:$SIZE_FLUTTER_LINUX" ] \
            && [ "$(sha256sum "$flutter_archive" | awk '{ print $1 }')" = \
                 "$SHA256_FLUTTER_LINUX" ] \
            || fail 'sealed Flutter SDK archive differs'
        [ -d "$pub_cache" ] && [ ! -L "$pub_cache" ] \
            && [ "$(stat -c '%u:%g:%a' -- "$pub_cache")" = 1000:1000:500 ] \
            || fail 'sealed Pub-cache root metadata differs'
    fi
    devcheck_archive=$inputs/verifier-images/devcheck.docker.tar.gz
    builder_archive=$inputs/build-images/deb-builder.docker.tar.gz

    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$devcheck_archive")" = \
      "1000:1000:400:1:$SIZE_DEV_CHECK_IMAGE_ARCHIVE" ] \
        && [ "$(sha256sum "$devcheck_archive" | awk '{ print $1 }')" = \
             "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" ] \
        || fail 'sealed devcheck image archive differs'
    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
    [ "$(stat -c '%u:%g:%a:%h:%s' -- "$builder_archive")" = \
      "1000:1000:400:1:$DEB_BUILDER_IMAGE_ARCHIVE_SIZE" ] \
        && [ "$(sha256sum "$builder_archive" | awk '{ print $1 }')" = \
             "$SHA256_DEB_BUILDER_IMAGE_ARCHIVE" ] \
        || fail 'sealed Debian-builder image archive differs'
    fi

    mkdir "$source_root"
    tar -xf "$FLUTTER_PEER_SOURCE_ARCHIVE" --no-same-owner -C "$source_root" \
        || fail 'cannot extract the exact Flutter-peer source archive'
    chown -R 1000:1000 "$source_root"
    chmod -R go-w "$source_root"
    [ -z "$(find "$source_root" -xdev ! -type l \
        \( -perm /022 -o -perm /6000 \) -print -quit)" ] \
        || fail 'exact Flutter-peer source has unsafe writable or special-bit metadata'
    install -d -m 0755 -o 1000 -g 1000 "$source_root/online/inputs"
    [ -f "$peer_script" ] && [ ! -L "$peer_script" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$peer_script")" = 1000:1000:755:1 ] \
        || fail 'exact Flutter-peer entry is absent or ambiguous'
    [ -f "$provenance" ] && [ ! -L "$provenance" ] \
        || fail 'exact offline-image verifier is absent or ambiguous'

    mount --bind "$source_root" "$source_root" \
        || fail 'cannot bind the exact Flutter-peer source read-only'
    mount -o remount,bind,ro,nodev,nosuid,noexec "$source_root" \
        || fail 'cannot seal the exact Flutter-peer source mount'
    FLUTTER_PEER_SOURCE_MOUNTED=1
    mount --bind "$inputs" "$source_root/online/inputs" \
        || fail 'cannot project sealed Flutter-peer inputs into the exact source'
    mount -o remount,bind,ro,nodev,nosuid,noexec "$source_root/online/inputs" \
        || fail 'cannot seal the Flutter-peer input projection'
    FLUTTER_PEER_ONLINE_MOUNTED=1
    case ",$(findmnt -n -o OPTIONS --target "$source_root")," in
        *,ro,*) ;;
        *) fail 'exact Flutter-peer source remains writable' ;;
    esac
    case ",$(findmnt -n -o OPTIONS --target "$source_root/online/inputs")," in
        *,ro,*) ;;
        *) fail 'Flutter-peer input projection remains writable' ;;
    esac
    cmp -s "$peer_script" "$FLUTTER_PEER_SCRIPT" \
        || fail 'sealed and exact-source Flutter-peer entries differ'

    load_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$provenance" verify-load \
                --archive "$devcheck_archive" \
                --archive-sha "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" \
                --archive-size "$SIZE_DEV_CHECK_IMAGE_ARCHIVE" \
                --role devcheck \
                --expected-id "$DEV_CHECK_IMAGE_ID" \
                --base "rust:1.75-slim@${DEV_CHECK_BASE_IMAGE_ID}" \
                --dockerfile-sha "$SHA256_DEV_CHECK_DOCKERFILE" \
                --dpkg-sha "$SHA256_DEV_CHECK_DPKG_MANIFEST" \
                --cargo-sha "$SHA256_DEV_CHECK_CARGO" \
                --rustc-sha "$SHA256_DEV_CHECK_RUSTC" \
                --debian-snapshot "$DEV_CHECK_DEBIAN_SNAPSHOT" \
                --security-snapshot "$DEV_CHECK_SECURITY_SNAPSHOT" \
                --source-date-epoch "$DEV_CHECK_SOURCE_DATE_EPOCH" \
                --config-id "$DEV_CHECK_IMAGE_CONFIG_ID" \
                --manifest-id "$DEV_CHECK_IMAGE_MANIFEST_ID"
    )" || fail 'devcheck archive verification/load failed'
    [ "$load_output" = "loaded and verified devcheck $DEV_CHECK_IMAGE_ID" ] \
        || fail "devcheck archive verification/load receipt differs: $load_output"

    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
    load_output="$(
        setpriv --reuid=1000 --regid=1000 --clear-groups \
            env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
            DOCKER_HOST="unix://$SOCK" DOCKER_CONFIG="$CONFIG_ROOT" \
            python3 -I -S "$provenance" verify-load \
                --archive "$builder_archive" \
                --archive-sha "$SHA256_DEB_BUILDER_IMAGE_ARCHIVE" \
                --archive-size "$DEB_BUILDER_IMAGE_ARCHIVE_SIZE" \
                --role deb-builder \
                --expected-id "$DEB_BUILDER_IMAGE_ID" \
                --base "ubuntu:18.04@${SHA256_BASEIMAGE_UBUNTU_1804}" \
                --dockerfile-sha "$SHA256_DEB_BUILDER_CERTIFICATION_DOCKERFILE" \
                --recipe-sha "$SHA256_DEB_BUILDER_DOCKERFILE" \
                --dpkg-sha "$SHA256_DEB_BUILDER_DPKG_MANIFEST" \
                --bootstrap-image-id "$DEB_BUILDER_BOOTSTRAP_IMAGE_ID" \
                --bootstrap-manifest-id "$DEB_BUILDER_BOOTSTRAP_MANIFEST_ID" \
                --source-date-epoch "$SOURCE_DATE_EPOCH_PIN" \
                --config-id "$DEB_BUILDER_CONFIG_ID" \
                --manifest-id "$DEB_BUILDER_MANIFEST_ID"
    )" || fail 'certified Debian-builder image verification/load failed'
    [ "$load_output" = "loaded and verified deb-builder $DEB_BUILDER_IMAGE_ID" ] \
        || fail "Debian-builder image receipt differs: $load_output"
    fi

    if /bin/bash "$FLUTTER_PEER_SCRIPT" --self-test-vm-authority \
        >"$ROOT/flutter-peer-root.out" 2>"$ROOT/flutter-peer-root.err"; then
        fail 'VM root passed the Flutter full-peer workload entry'
    fi
    [ ! -s "$ROOT/flutter-peer-root.out" ] \
        && [ "$(<"$ROOT/flutter-peer-root.err")" = \
          'flutter peer presentation smoke refuses host or container-root execution' ] \
        || fail 'root Flutter full-peer workload refusal differs'
    if setpriv --reuid=4001 --regid=4001 --clear-groups \
        /bin/bash "$FLUTTER_PEER_SCRIPT" --self-test-vm-authority \
        >"$ROOT/flutter-peer-foreign.out" 2>"$ROOT/flutter-peer-foreign.err"; then
        fail 'foreign principal passed the Flutter full-peer workload entry'
    fi
    [ ! -s "$ROOT/flutter-peer-foreign.out" ] \
        && [ "$(<"$ROOT/flutter-peer-foreign.err")" = \
          'verifier-VM entry preflight: VM Docker channel metadata differs' ] \
        || fail 'foreign Flutter full-peer workload refusal differs'
    if setpriv --reuid=1000 --regid=1000 --clear-groups \
        env DOCKER_HOST=unix:///tmp/forbidden-docker.sock \
        /bin/bash "$FLUTTER_PEER_SCRIPT" --self-test-vm-authority \
        >"$ROOT/flutter-peer-caller.out" 2>"$ROOT/flutter-peer-caller.err"; then
        fail 'caller Docker authority passed the Flutter full-peer workload entry'
    fi
    [ ! -s "$ROOT/flutter-peer-caller.out" ] \
        && [ "$(<"$ROOT/flutter-peer-caller.err")" = \
          'FATAL: caller DOCKER_HOST authority is forbidden' ] \
        || fail 'caller-authority Flutter full-peer workload refusal differs'

    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 0 ]; then
        [ ! -e "$provider_build" ] && [ ! -L "$provider_build" ] \
            && [ ! -e "$provider_installed" ] && [ ! -L "$provider_installed" ] \
            || fail 'Flutter peer input-provider preparation is already occupied'
        provider_source_sha="$(cd "$source_root" && sha256sum \
            libs/libxdo-sys-stub/native/build.py libs/libxdo-sys-stub/native/xdo.c \
            libs/libxdo-sys-stub/native/xdo.h libs/libxdo-sys-stub/native/xdo_version.h \
            | sha256sum | awk '{print $1}')"
        install -d -o 1000 -g 1000 -m 0700 "$provider_build"
        for provider_copy in first second; do
            install -d -o 1000 -g 1000 -m 0700 "$provider_build/$provider_copy"
            CONTAINER_ID="$(flutter_peer_provider_docker create \
                --pull=never --network=none --read-only --user 1000:1000 \
                --cap-drop=ALL --security-opt=no-new-privileges \
                --security-opt=apparmor=docker-default --pids-limit=128 \
                --memory=512m --memory-swap=512m --cpus=2 --ulimit core=0:0 \
                --mount "type=bind,source=$source_root,target=/source,readonly,bind-recursive=disabled" \
                --mount "type=bind,source=$provider_build/$provider_copy,target=/provider-build,bind-recursive=disabled" \
                --tmpfs /tmp:rw,noexec,nosuid,nodev,size=64m,mode=700,uid=1000,gid=1000 \
                "$DEV_CHECK_IMAGE_CONFIG_ID" /usr/bin/python3 -I -S \
                /source/libs/libxdo-sys-stub/native/build.py \
                --output /provider-build/libxdo.so.3)" \
                || fail 'cannot create the nonroot Flutter peer input-provider compiler'
            [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'input-provider compiler identity differs'
            inspect="$(flutter_peer_provider_docker inspect --format \
                '{{.Image}}|{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.Config.User}}|{{.HostConfig.Privileged}}|{{.HostConfig.PidMode}}|{{.HostConfig.IpcMode}}|{{.HostConfig.CgroupnsMode}}|{{json .HostConfig.Devices}}|{{json .HostConfig.PortBindings}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}' "$CONTAINER_ID")"
            [ "$inspect" = "$DEV_CHECK_IMAGE_CONFIG_ID|none|true|1000:1000|false||private|private|[]|{}|[\"ALL\"]|[\"no-new-privileges\",\"apparmor=docker-default\"]" ] \
                || fail 'Flutter peer input-provider compiler authority differs'
            inspect="$(flutter_peer_provider_docker inspect --format \
                '{{range $i, $m := .Mounts}}{{if $i}}{{println}}{{end}}{{$m.Type}}|{{$m.Source}}|{{$m.Destination}}|{{$m.RW}}{{end}}' "$CONTAINER_ID" | LC_ALL=C sort)"
            [ "$inspect" = "$(printf '%s\n' "bind|$source_root|/source|false" \
                "bind|$provider_build/$provider_copy|/provider-build|true" | LC_ALL=C sort)" ] \
                || fail 'Flutter peer input-provider compiler mounts differ'
            provider_output=$ROOT/flutter-peer-input-provider-$provider_copy.out
            flutter_peer_provider_docker start --attach "$CONTAINER_ID" >"$provider_output" 2>&1 \
                || { cat "$provider_output" >&2; fail 'Flutter peer input-provider compilation failed'; }
            [ "$(flutter_peer_provider_docker inspect --format '{{.State.Status}}:{{.State.ExitCode}}' "$CONTAINER_ID")" = exited:0 ] \
                || fail 'Flutter peer input-provider compiler did not join cleanly'
            flutter_peer_provider_docker rm "$CONTAINER_ID" >/dev/null
            CONTAINER_ID=
            [ -f "$provider_build/$provider_copy/libxdo.so.3" ] \
                && [ ! -L "$provider_build/$provider_copy/libxdo.so.3" ] \
                && [ "$(stat -c '%u:%g:%a:%h' "$provider_build/$provider_copy/libxdo.so.3")" = 1000:1000:644:1 ] \
                || fail 'Flutter peer compiled input-provider metadata differs'
            provider_bytes="$(stat -c '%s' "$provider_build/$provider_copy/libxdo.so.3")"
            [ "$provider_bytes" -gt 0 ] && [ "$provider_bytes" -le 1048576 ] \
                || fail 'Flutter peer compiled input-provider byte bound differs'
            provider_sha="$(sha256sum <"$provider_build/$provider_copy/libxdo.so.3" | awk '{print $1}')"
            [ "$(grep -Fxc "NATIVE_XDO_BUILD=pass sha256=$provider_sha bytes=$provider_bytes version=3.20160805.1-rustdesk24 source=checked-in" "$provider_output")" -eq 1 ] \
                || fail 'Flutter peer input-provider build receipt differs'
            cat "$provider_output"
        done
        cmp -s "$provider_build/first/libxdo.so.3" "$provider_build/second/libxdo.so.3" \
            || fail 'Flutter peer input-provider builds are not byte-identical'
        install -d -o 0 -g 0 -m 0555 "$provider_installed"
        install -o 0 -g 0 -m 0444 "$provider_build/first/libxdo.so.3" "$provider_installed/libxdo.so.3"
        [ "$(stat -c '%u:%g:%a:%h:%s' "$provider_installed/libxdo.so.3")" = "0:0:444:1:$provider_bytes" ] \
            && [ "$(sha256sum <"$provider_installed/libxdo.so.3" | awk '{print $1}')" = "$provider_sha" ] \
            || fail 'protected Flutter peer input-provider installation differs'
        printf 'FLUTTER_PEER_INPUT_PROVIDER_PREPARED=pass sha256=%s bytes=%s source_commit=%s source_sha256=%s builds=2 equality=bytes instrumentation=none root=disposable-guest-only fixed_path=/usr/lib/rustdesk-fork/libxdo.so.3\n' \
            "$provider_sha" "$provider_bytes" "$FLUTTER_PEER_SOURCE_COMMIT" "$provider_source_sha"
    fi

    if [ "$FLUTTER_INSTALLED_SETTINGS" -ne 0 ]; then
        settings_mode=--run
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 2 ] || settings_mode=--run-superseded
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 3 ] || settings_mode=--run-admin-failure
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 5 ] || settings_mode=--run-concurrent-stop
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 6 ] || settings_mode=--run-package
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 7 ] || settings_mode=--run-package-install
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 8 ] || settings_mode=--run-package-upgrade
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 9 ] || settings_mode=--run-package-conffiles
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 10 ] || settings_mode=--run-package-camera
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 11 ] || settings_mode=--run-package-camera-busy
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 12 ] || settings_mode=--run-package-remote
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 13 ] || settings_mode=--run-package-remote-network
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 14 ] || settings_mode=--run-package-remote-loss
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 15 ] || settings_mode=--run-package-remote-congestion
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 16 ] || settings_mode=--run-package-remote-backoff
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 17 ] || settings_mode=--run-package-remote-input-recovery
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 18 ] || settings_mode=--run-package-remote-input-loss
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 19 ] || settings_mode=--run-package-remote-input-congestion
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 20 ] || settings_mode=--run-package-remote-input-soak
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 21 ] || settings_mode=--run-package-remote-input-congestion-soak
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 22 ] || settings_mode=--run-package-remote-input-animation
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 23 ] || settings_mode=--run-package-remote-input-animation-congestion
        [ "$FLUTTER_INSTALLED_SETTINGS" -ne 24 ] || settings_mode=--run-package-remote-expired
        settings_extra=()
        if [ "$FLUTTER_INSTALLED_SETTINGS" -eq 4 ]; then
            settings_mode=--run-graphical
            settings_extra+=("$POLKIT_AGENT_ARCHIVE_SHA256")
        fi
        set +e
        /usr/bin/python3 -B -I -S "$VERIFY_REPO/scripts/test-linux-installed-settings.py" \
            "$settings_mode" "$source_root" "$app_input/linux-x86_64-flutter-app" \
            "$FLUTTER_APP_BUILD_CONTEXT" "$FLUTTER_APP_MANIFEST_SHA256" "$FLUTTER_APP_COMMIT" \
            "$provider_installed" "$DEV_CHECK_IMAGE_CONFIG_ID" "$CLIENT" "$SOCK" "$CONFIG_ROOT" \
            "$POLKIT_RUNTIME_CANDIDATE_ARCHIVE_SHA256" "$POLKIT_RUNTIME_CANDIDATE_MANIFEST_SHA256" \
            "$INSTALLED_SETTINGS_PROBE_COMMIT" "$INSTALLED_SETTINGS_PROBE_MANIFEST_SHA256" \
            "$INSTALLED_SETTINGS_PROBE_SHA256" "$INSTALLED_SETTINGS_PROBE_SIZE" "${settings_extra[@]}" \
            2>&1 | tee "$output"
        peer_status=${PIPESTATUS[0]}
        set -e
        [ "$peer_status" -eq 0 ] || fail "installed Flutter settings exited $peer_status"
        [ "$(sha256sum <"$provider_installed/libxdo.so.3" | awk '{print $1}')" = "$provider_sha" ] \
            || fail 'installed Flutter settings input provider changed'
    else
    peer_args=(
        --source-archive "$FLUTTER_PEER_SOURCE_ARCHIVE"
        --commit "$FLUTTER_PEER_SOURCE_COMMIT"
        --tree "$FLUTTER_PEER_SOURCE_TREE"
        --archive-sha256 "$FLUTTER_PEER_SOURCE_ARCHIVE_SHA256"
    )
    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        peer_args+=(--build-app "$FLUTTER_APP_BUILD_CONTEXT")
    else
        peer_args+=(--replay-app "$FLUTTER_APP_BUILD_CONTEXT" \
            --app-commit "$FLUTTER_APP_COMMIT" --app-tree "$FLUTTER_APP_TREE" \
            --app-recipe-sha256 "$FLUTTER_APP_RECIPE_SHA256" \
            --app-manifest-sha256 "$FLUTTER_APP_MANIFEST_SHA256")
    fi
    peer_args+=(--engine-context "$FLUTTER_APP_ENGINE_CONTEXT")
    [ "$FLUTTER_VIEWER_SUSPEND" -eq 0 ] || peer_args+=(--viewer-suspend)
    [ "$FLUTTER_SCREENSHOT_SAVE" -eq 0 ] || peer_args+=(--screenshot-save)
    [ "$FLUTTER_RECORDING_DIRECTORY" -ne 1 ] || peer_args+=(--recording-directory)
    [ "$FLUTTER_RECORDING_DIRECTORY" -ne 2 ] || peer_args+=(--incoming-recording)
    [ "$FLUTTER_VIEW_SCALING" -eq 0 ] || peer_args+=(--view-scaling)
    [ "$FLUTTER_SESSION_CLOSE" -ne 1 ] || peer_args+=(--session-close)
    [ "$FLUTTER_MONITOR_SWITCH" -ne 1 ] || peer_args+=(--monitor-switch)
    [ "$FLUTTER_RECENT_SEARCH" -eq 0 ] || peer_args+=(--recent-search)
    [ "$FLUTTER_ACCOUNT_STORES" -eq 0 ] || peer_args+=(--account-stores)
    [ "$FLUTTER_NATIVE_COMPONENTS" -eq 0 ] || peer_args+=(--native-components)
    [ "$FLUTTER_MONITOR_SWITCH" -ne 2 ] || peer_args+=(--monitor-burst)
    [ "$FLUTTER_SESSION_CLOSE" -ne 3 ] || peer_args+=(--wake-lock)
    [ "$FLUTTER_IMAGE_QUALITY" -eq 0 ] || peer_args+=(--image-quality)
    [ "$FLUTTER_QUALITY_RESTART" -eq 0 ] || peer_args+=(--quality-restart)
    [ "$FLUTTER_IMAGE_QUALITY_SAVE_FAILURE" -eq 0 ] || peer_args+=(--image-quality-save-failure)
    [ "$FLUTTER_AUDIO_MUTE" -eq 0 ] || peer_args+=(--audio-mute)
    [ "$FLUTTER_SESSION_CLOSE" -ne 2 ] || peer_args+=(--background-close)
    [ "$FLUTTER_THEME_RESTART" -eq 0 ] || peer_args+=(--theme-restart)
    [ "$FLUTTER_LANGUAGE_RESTART" -ne 1 ] || peer_args+=(--language-restart)
    [ "$FLUTTER_LANGUAGE_RESTART" -ne 2 ] || peer_args+=(--language-direction)
    [ "$FLUTTER_THEME_APPEARANCE" -eq 0 ] || peer_args+=(--theme-appearance)
    [ "$FLUTTER_THEME_SAVE_FAILURE" -eq 0 ] || peer_args+=(--theme-save-failure)
    [ "$FLUTTER_VIEWER_ISOLATION" -eq 0 ] || peer_args+=(--viewer-isolation)
    [ "$FLUTTER_CAMERA_UNAVAILABLE" -eq 0 ] || peer_args+=(--camera-unavailable)
    [ "$FLUTTER_CAMERA_SHARED" -eq 0 ] || peer_args+=(--camera-shared)
    [ "$FLUTTER_CAMERA_BUSY" -eq 0 ] || peer_args+=(--camera-busy)
    [ "$FLUTTER_VIEWER_SOAK" -eq 0 ] || peer_args+=(--viewer-soak)
    [ "$FLUTTER_INPUT_LATENCY" -eq 0 ] || peer_args+=(--input-latency)
    [ "$FLUTTER_INPUT_SOAK" -eq 0 ] || peer_args+=(--input-soak)
    case "$FLUTTER_CREDENTIAL_RESTART" in
        1) peer_args+=(--credential-restart) ;;
        2) peer_args+=(--credential-rotation) ;;
        3) peer_args+=(--credential-forget) ;;
        4) peer_args+=(--credential-menu) ;;
        5) peer_args+=(--credential-menu-accessible) ;;
        6) peer_args+=(--credential-retry) ;;
    esac
    [ "$FLUTTER_CLIPBOARD_TEXT" -ne 1 ] || peer_args+=(--clipboard-text)
    [ "$FLUTTER_CLIPBOARD_TEXT" -ne 2 ] || peer_args+=(--clipboard-images)
    case "$FLUTTER_MOUSE_INPUT" in
        1) peer_args+=(--mouse-input) ;;
        2) peer_args+=(--mouse-retirement) ;;
    esac
    case "$FLUTTER_KEYBOARD_INPUT" in
        1) peer_args+=(--keyboard-input) ;;
        2) peer_args+=(--keyboard-retirement) ;;
        3) peer_args+=(--keyboard-modes) ;;
        6) peer_args+=(--keyboard-restart) ;;
        7) peer_args+=(--keyboard-save-failure) ;;
        8) peer_args+=(--keyboard-translate) ;;
        9) peer_args+=(--keyboard-repeat) ;;
        4) peer_args+=(--view-only) ;;
        5) peer_args+=(--view-only-save-failure) ;;
    esac
    local -a impairment_supervisor=()
    if [ "$FLUTTER_NETWORK_IMPAIRMENT" -ne 0 ]; then
        case "$FLUTTER_NETWORK_IMPAIRMENT" in
            1) peer_args+=(--network-impairment) ;;
            2) peer_args+=(--network-loss) ;;
            3) peer_args+=(--network-congestion) ;;
            4) peer_args+=(--input-recovery) ;;
            5) peer_args+=(--input-loss) ;;
            6) peer_args+=(--input-congestion) ;;
            7) peer_args+=(--congestion-soak) ;;
            8) peer_args+=(--input-congestion-soak) ;;
        esac
        impairment_supervisor=(/usr/bin/python3 -I -S "$source_root/scripts/flutter-peer-netem.py"
            "$DEV_CHECK_IMAGE_CONFIG_ID" --)
    fi
    set +e
    "${impairment_supervisor[@]}" setpriv --reuid=1000 --regid=1000 --clear-groups \
        env -i PATH=/usr/bin:/bin LC_ALL=C HOME=/nonexistent \
        "${peer_environment[@]}" \
        /bin/bash "$peer_script" "${peer_args[@]}" \
        2>&1 | tee "$output"
    peer_status=${PIPESTATUS[0]}
    set -e
    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 0 ]; then
        [ "$(stat -c '%u:%g:%a:%h:%s' "$provider_installed/libxdo.so.3")" = "0:0:444:1:$provider_bytes" ] \
            && [ "$(sha256sum <"$provider_installed/libxdo.so.3" | awk '{print $1}')" = "$provider_sha" ] \
            || fail 'protected Flutter peer input provider changed during replay'
        printf 'FLUTTER_PEER_INPUT_PROVIDER_RETIRED=pass sha256=%s unchanged=before-after peer_status=%s\n' \
            "$provider_sha" "$peer_status"
    fi
    [ "$peer_status" -eq 0 ] \
        || { tail -n 240 "$output" >&2; fail "Flutter full-peer workload exited with status $peer_status"; }
    [ "$(stat -c '%s' -- "$output")" -le 8388608 ] \
        || fail 'Flutter full-peer workload output exceeds its bound'
    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        local recipe_sha
        recipe_sha="$(sha256sum "$source_root/scripts/smoke-flutter-peer-presentation-stage.sh" | awk '{print $1}')"
        [ "$(grep -Ec "^LINUX_FLUTTER_APP_PREPARED=pass commit=$FLUTTER_PEER_SOURCE_COMMIT tree=$FLUTTER_PEER_SOURCE_TREE pending=[.]linux-flutter-pending-[0-9a-f]{64} manifest_sha256=[0-9a-f]{64} recipe_sha256=$recipe_sha epoch=$SOURCE_DATE_EPOCH_PIN drivers=excluded network=none containers=joined$" "$output")" -eq 1 ] \
            || fail 'actual Linux Flutter app preparation receipt is absent or duplicated'
    else
    [ "$(grep -Fxc "LINUX_FLUTTER_APP_ADMITTED=pass harness_commit=$FLUTTER_PEER_SOURCE_COMMIT app_commit=$FLUTTER_APP_COMMIT app_tree=$FLUTTER_APP_TREE manifest_sha256=$FLUTTER_APP_MANIFEST_SHA256 execution=vm-private build=absent" "$output")" -eq 1 ] \
        && [ "$(grep -Fxc "LINUX_FLUTTER_DRIVERS_COMPILED=pass files=$((3 + (FLUTTER_MONITOR_SWITCH != 0))) builds=2 equality=bytes app=unbuilt" "$output")" -eq 1 ] \
        || fail 'Linux replay app admission or native driver compilation receipt differs'
    if grep -Eq '^LINUX_FLUTTER_APP_COMPILED=|^FLUTTER_PEER_BUILD_PHASE=' "$output"; then
        fail 'Linux replay unexpectedly built an app'
    fi
    local peer_scenario=focus-reconnect-resource peer_cycles=6
    if [ "$FLUTTER_NATIVE_COMPONENTS" -eq 1 ]; then
        peer_scenario=native-components
        peer_cycles=1
    elif [ "$FLUTTER_INPUT_LATENCY" -eq 1 ]; then
        peer_scenario=input-latency
        peer_cycles=1
    elif [ "$FLUTTER_INPUT_SOAK" -eq 1 ]; then
        peer_scenario=input-soak
        peer_cycles=1
    elif [ "$FLUTTER_VIEWER_SOAK" -eq 1 ]; then
        peer_scenario=viewer-soak
        peer_cycles=1
    elif [ "$FLUTTER_VIEWER_ISOLATION" -eq 1 ]; then
        peer_scenario=viewer-isolation
        peer_cycles=1
    elif [ "$FLUTTER_CAMERA_SHARED" -eq 1 ]; then
        peer_scenario=camera-shared
        peer_cycles=1
    elif [ "$FLUTTER_CAMERA_BUSY" -eq 1 ]; then
        peer_scenario=camera-busy
        peer_cycles=1
    elif [ "$FLUTTER_CAMERA_UNAVAILABLE" -eq 1 ]; then
        peer_scenario=camera-unavailable
        peer_cycles=1
    elif [ "$FLUTTER_THEME_SAVE_FAILURE" -eq 1 ]; then
        peer_scenario=theme-save-failure
        peer_cycles=1
    elif [ "$FLUTTER_THEME_APPEARANCE" -eq 1 ]; then
        peer_scenario=theme-appearance
        peer_cycles=1
    elif [ "$FLUTTER_LANGUAGE_RESTART" -eq 2 ]; then
        peer_scenario=language-direction
        peer_cycles=1
    elif [ "$FLUTTER_LANGUAGE_RESTART" -eq 1 ]; then
        peer_scenario=language-restart
        peer_cycles=1
    elif [ "$FLUTTER_THEME_RESTART" -eq 1 ]; then
        peer_scenario=theme-restart
        peer_cycles=1
    elif [ "$FLUTTER_CREDENTIAL_RESTART" -eq 6 ]; then
        peer_scenario=credential-retry
        peer_cycles=1
    elif [ "$FLUTTER_CREDENTIAL_RESTART" -eq 5 ]; then
        peer_scenario=credential-menu-accessible
        peer_cycles=1
    elif [ "$FLUTTER_CREDENTIAL_RESTART" -eq 4 ]; then
        peer_scenario=credential-menu
        peer_cycles=1
    elif [ "$FLUTTER_CREDENTIAL_RESTART" -eq 3 ]; then
        peer_scenario=credential-forget
        peer_cycles=1
    elif [ "$FLUTTER_CREDENTIAL_RESTART" -eq 2 ]; then
        peer_scenario=credential-rotation
        peer_cycles=1
    elif [ "$FLUTTER_CREDENTIAL_RESTART" -eq 1 ]; then
        peer_scenario=credential-restart
        peer_cycles=1
    elif [ "$FLUTTER_AUDIO_MUTE" -eq 1 ]; then
        peer_scenario=audio-mute
        peer_cycles=1
    elif [ "$FLUTTER_IMAGE_QUALITY_SAVE_FAILURE" -eq 1 ]; then
        peer_scenario=image-quality-save-failure
        peer_cycles=1
    elif [ "$FLUTTER_QUALITY_RESTART" -eq 1 ]; then
        peer_scenario=quality-restart
        peer_cycles=1
    elif [ "$FLUTTER_IMAGE_QUALITY" -eq 1 ]; then
        peer_scenario=image-quality
        peer_cycles=1
    elif [ "$FLUTTER_RECENT_SEARCH" -eq 1 ]; then
        peer_scenario=recent-search
        peer_cycles=1
    elif [ "$FLUTTER_MONITOR_SWITCH" -eq 2 ]; then
        peer_scenario=monitor-burst
        peer_cycles=1
    elif [ "$FLUTTER_MONITOR_SWITCH" -eq 1 ]; then
        peer_scenario=monitor-switch
        peer_cycles=1
    elif [ "$FLUTTER_SESSION_CLOSE" -eq 3 ]; then
        peer_scenario=wake-lock
        peer_cycles=1
    elif [ "$FLUTTER_SESSION_CLOSE" -eq 2 ]; then
        peer_scenario=background-close
        peer_cycles=1
    elif [ "$FLUTTER_SESSION_CLOSE" -eq 1 ]; then
        peer_scenario=session-close
        peer_cycles=1
    elif [ "$FLUTTER_VIEW_SCALING" -eq 1 ]; then
        peer_scenario=view-scaling
        peer_cycles=1
    elif [ "$FLUTTER_RECORDING_DIRECTORY" -eq 2 ]; then
        peer_scenario=incoming-recording
        peer_cycles=1
    elif [ "$FLUTTER_RECORDING_DIRECTORY" -eq 1 ]; then
        peer_scenario=recording-directory
        peer_cycles=1
    elif [ "$FLUTTER_SCREENSHOT_SAVE" -eq 1 ]; then
        peer_scenario=screenshot-save
        peer_cycles=1
    elif [ "$FLUTTER_MOUSE_INPUT" -eq 2 ]; then
        peer_scenario=mouse-retirement
        peer_cycles=1
    elif [ "$FLUTTER_MOUSE_INPUT" -eq 1 ]; then
        peer_scenario=mouse-input
        peer_cycles=1
    elif [ "$FLUTTER_KEYBOARD_INPUT" -eq 9 ]; then
        peer_scenario=keyboard-repeat
        peer_cycles=1
    elif [ "$FLUTTER_KEYBOARD_INPUT" -eq 8 ]; then
        peer_scenario=keyboard-translate
        peer_cycles=1
    elif [ "$FLUTTER_KEYBOARD_INPUT" -eq 7 ]; then
        peer_scenario=keyboard-save-failure
        peer_cycles=1
    elif [ "$FLUTTER_KEYBOARD_INPUT" -eq 6 ]; then
        peer_scenario=keyboard-restart
        peer_cycles=1
    elif [ "$FLUTTER_KEYBOARD_INPUT" -eq 5 ]; then
        peer_scenario=view-only-save-failure
        peer_cycles=1
    elif [ "$FLUTTER_KEYBOARD_INPUT" -eq 4 ]; then
        peer_scenario=view-only
        peer_cycles=1
    elif [ "$FLUTTER_KEYBOARD_INPUT" -eq 3 ]; then
        peer_scenario=keyboard-modes
        peer_cycles=1
    elif [ "$FLUTTER_KEYBOARD_INPUT" -eq 2 ]; then
        peer_scenario=keyboard-retirement
        peer_cycles=1
    elif [ "$FLUTTER_KEYBOARD_INPUT" -eq 1 ]; then
        peer_scenario=keyboard-input
        peer_cycles=1
    elif [ "$FLUTTER_CLIPBOARD_TEXT" -eq 2 ]; then
        peer_scenario=clipboard-images
        peer_cycles=1
    elif [ "$FLUTTER_CLIPBOARD_TEXT" -eq 1 ]; then
        peer_scenario=clipboard-text
        peer_cycles=1
    elif [ "$FLUTTER_VIEWER_SUSPEND" -eq 1 ]; then
        peer_scenario=viewer-suspend
        peer_cycles=1
    elif [ "$FLUTTER_NETWORK_IMPAIRMENT" -ne 0 ]; then
        peer_scenario=network-impairment
        [ "$FLUTTER_NETWORK_IMPAIRMENT" -ne 2 ] || peer_scenario=network-loss
        [ "$FLUTTER_NETWORK_IMPAIRMENT" -ne 3 ] || peer_scenario=network-congestion
        [ "$FLUTTER_NETWORK_IMPAIRMENT" -ne 4 ] || peer_scenario=input-recovery
        [ "$FLUTTER_NETWORK_IMPAIRMENT" -ne 5 ] || peer_scenario=input-loss
        [ "$FLUTTER_NETWORK_IMPAIRMENT" -ne 6 ] || peer_scenario=input-congestion
        [ "$FLUTTER_NETWORK_IMPAIRMENT" -ne 7 ] || peer_scenario=congestion-soak
        [ "$FLUTTER_NETWORK_IMPAIRMENT" -ne 8 ] || peer_scenario=input-congestion-soak
        peer_cycles=1
        [ "$(grep -Fxc 'FLUTTER_PEER_NETEM_JOINED status=0 namespace=retired socket=removed' "$output")" -eq 1 ] \
            || fail 'packet impairment supervisor did not join cleanly'
    fi
    [ "$(grep -Fxc \
      "FLUTTER_PEER_PRESENTATION_SMOKE_OK commit=$FLUTTER_PEER_SOURCE_COMMIT tree=$FLUTTER_PEER_SOURCE_TREE archive_sha256=$FLUTTER_PEER_SOURCE_ARCHIVE_SHA256 flutter=$FLUTTER_VERSION tools=$FLUTTER_PEER_TOOLS_MODE scope=linux-x11-full-peer-$peer_scenario network=owned-none-namespace app_commit=$FLUTTER_APP_COMMIT app_tree=$FLUTTER_APP_TREE manifest_sha256=$FLUTTER_APP_MANIFEST_SHA256 build=absent" \
      "$output")" -eq 1 ] \
        || fail 'Flutter full-peer product verdict is absent or duplicated'
    local runtime_instrumentation=none
    [ "$peer_scenario" != incoming-recording ] || runtime_instrumentation=recording-write-interposer
    [ "$(grep -Fxc "FLUTTER_PEER_RUNTIME_CYCLES_OK cycles=$peer_cycles instrumentation=$runtime_instrumentation" "$output")" -eq 1 ] \
        || fail 'Flutter full-peer repeated lifecycle verdict is absent or duplicated'
    for cycle in $(seq 1 "$peer_cycles"); do
        [ "$(grep -Fxc \
          "FLUTTER_PEER_RUNTIME_CYCLE_OK cycle=$cycle instrumentation=$runtime_instrumentation viewer=joined server=joined" \
          "$output")" -eq 1 ] \
            || fail "Flutter full-peer lifecycle cycle $cycle is absent or duplicated"
    done
    fi
    fi
    [ -z "$("$CLIENT" --host "unix://$SOCK" ps -aq)" ] \
        || fail 'Flutter full-peer workload left a container'
    local -a retired_images=("$DEV_CHECK_IMAGE_CONFIG_ID")
    [ "$FLUTTER_APP_BUILD_ONLY" -eq 0 ] || retired_images+=("$DEB_BUILDER_CONFIG_ID")
    "$CLIENT" --host "unix://$SOCK" image rm "${retired_images[@]}" >/dev/null \
        || fail 'Flutter full-peer images could not be retired'
    [ -z "$("$CLIENT" --host "unix://$SOCK" image ls -aq)" ] \
        || fail 'Flutter full-peer workload left an image'
    [ "$(sha256sum "$FLUTTER_PEER_SOURCE_ARCHIVE" | awk '{ print $1 }')" = \
      "$source_archive_sha" ] \
        || fail 'focused Flutter-peer source archive changed during execution'
    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        [ "$(stat -c '%u:%g:%a:%h:%s' -- "$flutter_archive")" = \
          "1000:1000:400:1:$SIZE_FLUTTER_LINUX" ] \
            && [ "$(sha256sum "$flutter_archive" | awk '{ print $1 }')" = \
                 "$SHA256_FLUTTER_LINUX" ] \
            || fail 'sealed Flutter SDK archive changed during execution'
        [ "$(stat -c '%u:%g:%a' -- "$pub_cache")" = 1000:1000:500 ] \
            || fail 'sealed Pub cache changed during execution'
    fi

    stop_docker_authority
    umount "$source_root/online/inputs" \
        || fail 'cannot retire the Flutter-peer input projection'
    FLUTTER_PEER_ONLINE_MOUNTED=0
    umount "$source_root" || fail 'cannot retire the read-only Flutter-peer source mount'
    FLUTTER_PEER_SOURCE_MOUNTED=0
    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        umount "$engine_input" || fail 'cannot retire the selected inert engine mount'
        ENGINE_INPUT_MOUNTS=()
        umount "$app_output" || fail 'cannot retire the inert Linux Flutter app output mount'
        FLUTTER_APP_OUTPUT_MOUNTED=0
    else
        umount "$app_input" || fail 'cannot retire the inert Linux Flutter app input mount'
        FLUTTER_APP_INPUT_MOUNTED=0
        umount "$failure_root" || fail 'cannot retire the Flutter peer failure-output mount'
        FLUTTER_PEER_FAILURE_MOUNTED=0
    fi
    umount "$sealed_root" || fail 'cannot retire the sealed Flutter-peer input mount'
    SEALED_INPUTS_MOUNTED=0
    if [ "$FLUTTER_APP_BUILD_ONLY" -eq 1 ]; then
        printf 'LINUX_FLUTTER_APP_BUILD_VM=pass commit=%s tree=%s archive=%s flutter=%s epoch=%s builder=%s root=refused foreign=refused caller=refused network=none inputs=readonly-landlocked drivers=excluded cleanup=joined\n' \
            "$FLUTTER_PEER_SOURCE_COMMIT" "$FLUTTER_PEER_SOURCE_TREE" "$FLUTTER_PEER_SOURCE_ARCHIVE_SHA256" \
            "$FLUTTER_VERSION" "$SOURCE_DATE_EPOCH_PIN" "$DEB_BUILDER_CONFIG_ID"
    elif [ "$FLUTTER_INSTALLED_SETTINGS" -ne 0 ]; then
        printf 'LINUX_INSTALLED_SETTINGS_VM=pass harness=%s manifest=%s network=none root=disposable-guest-only app_build=absent cleanup=joined\n' \
            "$FLUTTER_PEER_SOURCE_COMMIT" "$FLUTTER_APP_MANIFEST_SHA256"
    else
    printf 'LINUX_FLUTTER_APP_REPLAY_VM=pass harness_commit=%s harness_tree=%s archive=%s app_commit=%s app_tree=%s manifest_sha256=%s driver_runtime=%s uid=1000 gid=1000 root=refused foreign=refused caller=refused vm_network=none container_network=owned-none-namespace artifact=readonly-landlocked build=absent cleanup=joined\n' \
        "$FLUTTER_PEER_SOURCE_COMMIT" "$FLUTTER_PEER_SOURCE_TREE" "$FLUTTER_PEER_SOURCE_ARCHIVE_SHA256" \
        "$FLUTTER_APP_COMMIT" "$FLUTTER_APP_TREE" "$FLUTTER_APP_MANIFEST_SHA256" "$DEV_CHECK_IMAGE_CONFIG_ID"
    fi
}

cleanup() {
    local status=$? daemon_status=0
    trap - EXIT HUP INT TERM
    if [ "$ENGINE_OUTPUT_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-flutter-engine-output 2>/dev/null || status=1
        ENGINE_OUTPUT_MOUNTED=0
    fi
    if [ "$LIFECYCLE_LIBS_MOUNTED" -eq 1 ]; then
        umount /var/tmp/rustdesk-systemd-lifecycle/runtime-libs 2>/dev/null \
            || status=1
        LIFECYCLE_LIBS_MOUNTED=0
    fi
    if [ -n "$CONTAINER_ID" ] && [ -x "$CLIENT" ]; then
        "$CLIENT" --host "unix://$SOCK" rm -f "$CONTAINER_ID" >/dev/null 2>&1 \
            || status=1
        CONTAINER_ID=
    fi
    if [ -n "$DAEMON_PID" ]; then
        if kill -0 "$DAEMON_PID" 2>/dev/null; then
            kill -TERM "$DAEMON_PID" 2>/dev/null || daemon_status=1
        fi
        wait "$DAEMON_PID" 2>/dev/null || daemon_status=$?
        [ "$daemon_status" -eq 0 ] || [ "$daemon_status" -eq 143 ] || status=1
        DAEMON_PID=
    fi
    if [ "$FLUTTER_PEER_ONLINE_MOUNTED" -eq 1 ]; then
        umount "$ROOT/flutter-peer-source/online/inputs" 2>/dev/null || status=1
        FLUTTER_PEER_ONLINE_MOUNTED=0
    fi
    if [ "$FLUTTER_PEER_SOURCE_MOUNTED" -eq 1 ]; then
        umount "$ROOT/flutter-peer-source" 2>/dev/null || status=1
        FLUTTER_PEER_SOURCE_MOUNTED=0
    fi
    if [ "$FLUTTER_PEER_FAILURE_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-flutter-peer-failure 2>/dev/null || status=1
        FLUTTER_PEER_FAILURE_MOUNTED=0
    fi
    if [ "$FLUTTER_APP_OUTPUT_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-linux-flutter-app-output 2>/dev/null || status=1
        FLUTTER_APP_OUTPUT_MOUNTED=0
    fi
    if [ "$FLUTTER_APP_INPUT_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-linux-flutter-app-input 2>/dev/null || status=1
        FLUTTER_APP_INPUT_MOUNTED=0
    fi
    if [ "$RUST_AUDIT_VENDOR_MOUNTED" -eq 1 ]; then
        umount "$ROOT/rust-audit-source/online/cargo-vendor" 2>/dev/null || status=1
        RUST_AUDIT_VENDOR_MOUNTED=0
    fi
    if [ "$APPLE_VENDOR_MOUNTED" -eq 1 ]; then
        umount "$ROOT/apple-conform-source/online/cargo-vendor" 2>/dev/null || status=1
        APPLE_VENDOR_MOUNTED=0
    fi
    if [ "$ANDROID_RUST_ONLINE_MOUNTED" -eq 1 ]; then
        umount "$ROOT/android-rust-target-source/online/inputs" 2>/dev/null || status=1
        ANDROID_RUST_ONLINE_MOUNTED=0
    fi
    if [ "$ANDROID_EMULATOR_ONLINE_MOUNTED" -eq 1 ]; then
        umount "$ROOT/android-emulator-app-source/online" 2>/dev/null || status=1
        ANDROID_EMULATOR_ONLINE_MOUNTED=0
    fi
    if [ "$ANDROID_EMULATOR_RUNTIME_ONLINE_MOUNTED" -eq 1 ]; then
        umount "$ROOT/android-emulator-runtime-source/online" 2>/dev/null || status=1
        ANDROID_EMULATOR_RUNTIME_ONLINE_MOUNTED=0
    fi
    if [ "$ANDROID_ARTIFACT_OUTPUT_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-android-artifact-output 2>/dev/null || status=1
        ANDROID_ARTIFACT_OUTPUT_MOUNTED=0
    fi
    if [ "$ANDROID_ARTIFACT_INPUT_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-android-artifact-input 2>/dev/null || status=1
        ANDROID_ARTIFACT_INPUT_MOUNTED=0
    fi
    if [ "$ANDROID_PEER_ARTIFACT_INPUT_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-android-peer-artifact-input 2>/dev/null || status=1
        ANDROID_PEER_ARTIFACT_INPUT_MOUNTED=0
    fi
    if [ "$ANDROID_RUNTIME_FAILURE_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-android-runtime-failure 2>/dev/null || status=1
        ANDROID_RUNTIME_FAILURE_MOUNTED=0
    fi
    if [ "$SEALED_INPUTS_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-sealed-inputs 2>/dev/null || status=1
        SEALED_INPUTS_MOUNTED=0
    fi
    for engine_mount in "${ENGINE_INPUT_MOUNTS[@]}"; do
        umount "$engine_mount" 2>/dev/null || status=1
    done
    ENGINE_INPUT_MOUNTS=()
    if [ "$status" -ne 0 ] && [ -f "$LOG" ]; then
        tail -n 160 "$LOG" >&2 || true
    fi
    exit "$status"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

[ "$(id -u)" = 0 ] || fail 'guest authority probe must run as VM-local root'
[ "$(id -g)" = 0 ] || fail 'guest authority probe must have a VM-local root primary group'
ulimit -Hn "$VERIFIER_VM_NOFILE_LIMIT" \
    || fail 'verifier descriptor hard limit cannot be established'
ulimit -Sn "$VERIFIER_VM_NOFILE_LIMIT" \
    || fail 'verifier descriptor soft limit cannot be established'
[ "$(ulimit -Sn):$(ulimit -Hn)" = \
  "$VERIFIER_VM_NOFILE_LIMIT:$VERIFIER_VM_NOFILE_LIMIT" ] \
    || fail 'verifier descriptor limit differs'
[ "$(cat /proc/1/comm)" = systemd ] || fail 'guest PID 1 is not systemd'
[ -r /etc/os-release ] || fail 'guest OS identity is absent'
# shellcheck source=/dev/null
. /etc/os-release
[ "${ID:-}" = debian ] && [ "${VERSION_CODENAME:-}" = bookworm ] \
    || fail 'guest is not the pinned Debian bookworm base'
[[ "$EXPECTED_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] \
    || fail 'Docker version pin is malformed'
case "$EXPECTED_SIZE" in 0|*[!0-9]*|'') fail 'Docker size pin is malformed' ;; esac
[[ "$EXPECTED_SHA256" =~ ^[0-9a-f]{64}$ ]] || fail 'Docker digest pin is malformed'
if [ "$FLUTTER_CAMERA_NATIVE" -eq 1 ]; then
    [ "$EXPECTED_KERNEL_RELEASE" = 6.1.0-50-amd64 ] || fail 'camera kernel pin differs'
else
    [[ "$EXPECTED_KERNEL_RELEASE" =~ ^[0-9]+\.[0-9]+\.[0-9]+-[0-9]+-cloud-amd64$ ]] \
        || fail 'kernel-release pin is malformed'
fi
[[ "$EXPECTED_ROOT_UUID" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]] \
    || fail 'root-filesystem UUID pin is malformed'
[ "$(uname -r)" = "$EXPECTED_KERNEL_RELEASE" ] \
    || fail 'running guest kernel release differs'
expected_cmdline="root=UUID=$EXPECTED_ROOT_UUID rw rootfstype=ext4 rootwait console=ttyS0,115200n8 rustdesk.verifier_vm=1 systemd.mask=systemd-networkd-wait-online.service systemd.mask=ssh.service systemd.mask=ssh.socket"
if [ "$FLUTTER_CAMERA_NATIVE" -eq 1 ]; then
    expected_cmdline+=' rustdesk.media_vm=1 systemd.mask=serial-getty@ttyS0.service'
    for service in cloud-init-local cloud-init cloud-config cloud-final; do
        expected_cmdline+=" systemd.mask=$service.service"
    done
fi
[ "$(< /proc/cmdline)" = "$expected_cmdline" ] \
    || fail 'running guest kernel command line differs'
for masked_unit in systemd-networkd-wait-online.service ssh.service ssh.socket; do
    mask="/run/systemd/generator.early/$masked_unit"
    [ -L "$mask" ] && [ "$(readlink -- "$mask")" = /dev/null ] \
        || fail "runtime boot mask is absent: $masked_unit"
done
[ -f "$DOCKER_ARCHIVE" ] && [ ! -L "$DOCKER_ARCHIVE" ] \
    || fail 'Docker bundle is not one regular payload file'
[ -f "$ENTRY_PREFLIGHT" ] && [ ! -L "$ENTRY_PREFLIGHT" ] \
    || fail 'verifier-entry preflight is not one regular payload file'
# shellcheck source=/dev/null
source "$VERIFY_REPO/scripts/pins.env"
readonly FLUTTER_PEER_TOOLS_MODE=offline-resolved
provision_git_runtime
readonly FLUTTER_PEER_SCRIPT="$VERIFY_REPO/scripts/smoke-flutter-peer-presentation.sh"
[ "$ENTRY_PREFLIGHT" = "$VERIFY_REPO/scripts/verify-vm-entry-preflight.sh" ] \
    || fail 'main verifier and guest probe use different entry-preflight paths'
entry_source_metadata="$(stat -c '%F:%u:%g:%a:%h' -- \
    "$VERIFY_REPO/scripts/verify-vm-entry-preflight.sh")" \
    || fail 'main verifier entry-preflight metadata cannot be read'
[ "$(stat -c '%s:%h' -- "$DOCKER_ARCHIVE")" = "$EXPECTED_SIZE:1" ] \
    || fail 'Docker bundle size or link count differs inside the guest'
[ "$(sha256sum "$DOCKER_ARCHIVE" | awk '{print $1}')" = "$EXPECTED_SHA256" ] \
    || fail 'Docker bundle digest differs inside the guest'
mount_options="$(findmnt -n -o OPTIONS --target "$DOCKER_ARCHIVE")" \
    || fail 'Docker bundle payload mount is absent'
case ",$mount_options," in *,ro,*) ;; *) fail 'Docker payload is not read-only' ;; esac
case ",$mount_options," in *,nodev,*) ;; *) fail 'Docker payload permits devices' ;; esac
case ",$mount_options," in *,nosuid,*) ;; *) fail 'Docker payload permits set-user-ID execution' ;; esac
case ",$mount_options," in *,noexec,*) ;; *) fail 'Docker payload permits direct execution' ;; esac
printf 'VERIFIER_VM_ENTRY_SOURCE=metadata=%s mount=noexec-readonly\n' \
    "$entry_source_metadata"

[ "$(cat /sys/module/apparmor/parameters/enabled)" = Y ] \
    || fail 'AppArmor kernel enforcement is not enabled'
parser="$(PATH="$DAEMON_PATH" command -v apparmor_parser)" \
    || fail 'pinned cloud base AppArmor parser is not on the daemon search path'
parser="$(readlink -f -- "$parser")" \
    || fail 'pinned cloud base AppArmor parser cannot be resolved'
[ -f "$parser" ] && [ ! -L "$parser" ] && [ -x "$parser" ] \
    || fail 'pinned cloud base AppArmor parser is not one executable file'
[ "$(stat -c '%u:%g:%a:%h' -- "$parser")" = 0:0:755:1 ] \
    || fail 'pinned cloud base AppArmor parser metadata differs'
case "$("$parser" --version 2>&1 | head -n 1)" in
    'AppArmor parser version '*) ;;
    *) fail 'pinned cloud base AppArmor parser identity differs' ;;
esac

mapfile -t interfaces < <(find /sys/class/net -mindepth 1 -maxdepth 1 -printf '%f\n' | LC_ALL=C sort)
[ "${#interfaces[@]}" -eq 1 ] && [ "${interfaces[0]}" = lo ] \
    || fail "networkless VM has an unexpected interface inventory: ${interfaces[*]}"
[ "$(cat /proc/sys/net/ipv4/ip_forward)" = 0 ] \
    || fail 'guest IPv4 forwarding is enabled before Docker'
[ "$(cat /proc/sys/net/ipv6/conf/all/forwarding)" = 0 ] \
    || fail 'guest IPv6 forwarding is enabled before Docker'
network_inventory >"$ROOT.network-before"

mkdir -p "$AUTHORITY_ROOT" "$BIN" "$CONFIG_ROOT" "$DATA" "$EXEC" \
    "$ROOT/rootfs/bin" "$ROOT/rootfs/lib" "$ROOT/rootfs/lib64"
chmod 0755 "$AUTHORITY_ROOT"
chmod 0755 "$ROOT"
chmod 0700 "$DATA" "$EXEC"
archive_inventory="$(tar -tzf "$DOCKER_ARCHIVE")" || fail 'Docker bundle inventory cannot be read'
[ "$archive_inventory" = $'docker/\ndocker/runc\ndocker/containerd\ndocker/docker-init\ndocker/dockerd\ndocker/containerd-shim-runc-v2\ndocker/docker-proxy\ndocker/docker\ndocker/ctr' ] \
    || fail 'Docker bundle has a noncanonical member inventory or order'
tar -xzf "$DOCKER_ARCHIVE" --strip-components=1 --no-same-owner --no-same-permissions \
    -C "$BIN" \
    docker/runc docker/containerd docker/docker-init docker/dockerd \
    docker/containerd-shim-runc-v2 docker/docker-proxy docker/docker docker/ctr
[ ! -e "$CLIENT" ] && [ ! -L "$CLIENT" ] \
    || fail 'pinned cloud base unexpectedly supplies a Docker client'
mv -- "$BIN/docker" "$CLIENT"
chmod 0555 "$BIN" "$BIN"/* "$CLIENT"
[ "$(find "$BIN" -mindepth 1 -maxdepth 1 -type f -perm 0555 | wc -l)" -eq 7 ] \
    || fail 'extracted Docker binary inventory differs'
[ -z "$(find "$BIN" -mindepth 1 -maxdepth 1 ! -type f -print -quit)" ] \
    || fail 'extracted Docker bundle contains a non-regular entry'
[ "$(stat -c '%u:%g:%a:%h' -- "$CLIENT")" = 0:0:555:1 ] \
    || fail 'fixed VM Docker client metadata differs'

docker_version="$("$CLIENT" --version)"
dockerd_version="$($BIN/dockerd --version)"
case "$docker_version" in "Docker version $EXPECTED_VERSION,"*) ;; *) fail "Docker client version differs: $docker_version" ;; esac
case "$dockerd_version" in "Docker version $EXPECTED_VERSION,"*) ;; *) fail "Docker daemon version differs: $dockerd_version" ;; esac
printf '{}\n' >"$CONFIG"
printf 'rustdesk-verifier-vm-authority-v1 docker=%s\n' "$EXPECTED_VERSION" >"$MARKER"
chmod 0444 "$CONFIG" "$MARKER"
chmod 0555 "$CONFIG_ROOT"
[ "$(sha256sum "$CONFIG" | awk '{ print $1 }')" = \
  ca3d163bab055381827226140568f3bef7eaac187cebd76878e0b63e9e442356 ] \
    || fail 'canonical empty Docker configuration digest differs'

PATH="$DAEMON_PATH" \
    "$BIN/dockerd" \
        --host "unix://$SOCK" \
        --pidfile "$PIDFILE" \
        --data-root "$DATA" \
        --exec-root "$EXEC" \
        --bridge none \
        --iptables=false \
        --ip6tables=false \
        --ip-forward=false \
        --ip-masq=false \
        --userland-proxy=false \
        --group root \
        --log-level error \
        >"$LOG" 2>&1 &
DAEMON_PID=$!
[[ "$DAEMON_PID" =~ ^[1-9][0-9]*$ ]] || fail 'Docker daemon PID is malformed'

ready=0
server_version=
for _ in $(seq 1 300); do
    server_version=
    if [ -S "$SOCK" ]; then
        server_version="$(
            "$CLIENT" --host "unix://$SOCK" info --format '{{.ServerVersion}}' \
                2>/dev/null
        )" || server_version=
    fi
    if [ "$server_version" = "$EXPECTED_VERSION" ] && kill -0 "$DAEMON_PID" 2>/dev/null; then
        ready=1
        break
    fi
    kill -0 "$DAEMON_PID" 2>/dev/null || break
    sleep 0.1
done
[ "$ready" -eq 1 ] || fail 'guest-only Docker daemon did not become ready'
[ "$server_version" = "$EXPECTED_VERSION" ] || fail 'Docker server version differs'
[ "$(<"$PIDFILE")" = "$DAEMON_PID" ] || fail 'Docker daemon PID file differs'
docker_socket_gid=4000
if [ "$MODE" = rust-tests ] || [ "$MODE" = flutter-model-tests ] || [ "$MODE" = android-owner-tests ] || [ "$MODE" = android-peer-build ] || [ "$MODE" = cm-file-replay ] || [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ] || [ "$MODE" = android-emulator-runtime ] || [ "$MODE" = flutter-peer-presentation ] || [ "$MODE" = rust-audit ] || [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ] || [ "$MODE" = linux-service-receiver-tests ]; then
    docker_socket_gid=1000
fi
chown "0:$docker_socket_gid" "$SOCK"
chmod 0660 "$SOCK"
chmod 0444 "$PIDFILE"
[ "$(stat -c '%u:%g:%a' -- "$SOCK")" = "0:$docker_socket_gid:660" ] \
    || fail 'Docker Unix socket authority differs'
[ "$(readlink -f -- "/proc/$DAEMON_PID/exe")" = "$BIN/dockerd" ] \
    || fail 'Docker daemon executable identity differs before generation publication'
daemon_start="$(process_start_time "$DAEMON_PID")" \
    || fail 'Docker daemon start time cannot be read'
[[ "$daemon_start" =~ ^[1-9][0-9]*$ ]] || fail 'Docker daemon start time is malformed'
printf 'pid=%s start=%s daemon_sha256=%s client_sha256=%s\n' \
    "$DAEMON_PID" "$daemon_start" \
    "$(sha256sum "$BIN/dockerd" | awk '{ print $1 }')" \
    "$(sha256sum "$CLIENT" | awk '{ print $1 }')" \
    >"$DAEMON_IDENTITY"
chmod 0444 "$DAEMON_IDENTITY"
[ ! -e /sys/class/net/docker0 ] || fail 'Docker created a guest bridge despite --bridge=none'
[ "$(cat /proc/sys/net/ipv4/ip_forward)" = 0 ] \
    || fail 'Docker enabled guest IPv4 forwarding'
[ "$(cat /proc/sys/net/ipv6/conf/all/forwarding)" = 0 ] \
    || fail 'Docker enabled guest IPv6 forwarding'
network_inventory >"$ROOT.network-during"
cmp -s "$ROOT.network-before" "$ROOT.network-during" \
    || fail 'guest Docker created an INET listener'

if [ "$MODE" = debian-systemd-lifecycle ]; then
    run_debian_systemd_lifecycle
    printf 'VERIFIER_VM_AUTHORITY_SMOKE=pass guest=debian-12 kernel=%s direct_boot=on boot_masks=on docker=%s vm_network=none daemon_bridge=none daemon_forwarding=off daemon_firewall=off lifecycle=installed-debian-artifact\n' \
        "$EXPECTED_KERNEL_RELEASE" "$EXPECTED_VERSION"
    exit 0
fi

if [ "$MODE" = debian-maintainer-tests ]; then
    run_debian_maintainer_tests
    exit 0
fi

if [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ]; then
    run_linux_flutter_engine_prepare
    exit 0
fi









if [ "$MODE" = dart-audit ]; then
    run_dart_audit
    exit 0
fi

if [ "$MODE" = rust-audit ]; then
    run_rust_audit
    exit 0
fi

if [ "$MODE" = apple-conform ]; then
    run_apple_conform
    exit 0
fi




if [ "$MODE" = rust-tests ]; then
    run_rust_tests
    exit 0
fi



if [ "$MODE" = harness-tests ]; then
    run_harness_tests
    exit 0
fi
if [ "$MODE" = libyuv-port-tests ]; then
    run_compiled_component_tests
    exit 0
fi
if [ "$MODE" = linux-service-receiver-tests ]; then
    run_linux_service_receiver_tests
    exit 0
fi

if [ "$MODE" = android-owner-tests ]; then
    run_android_owner_tests
    exit 0
fi

if [ "$MODE" = android-emulator-boot ] || [ "$MODE" = android-emulator-app ] \
   || [ "$MODE" = android-emulator-runtime ]; then
    provision_android_kvm
fi

if [ "$MODE" = android-peer-build ]; then
    run_android_peer_build
    exit 0
fi

if [ "$MODE" = cm-file-replay ]; then
    run_cm_file_replay
    exit 0
fi

if [ "$MODE" = android-emulator-boot ]; then
    run_android_emulator_boot
    exit 0
fi

if [ "$MODE" = android-emulator-app ]; then
    run_android_emulator_app
    exit 0
fi

if [ "$MODE" = android-emulator-runtime ]; then
    run_android_emulator_runtime
    exit 0
fi

if [ "$MODE" = flutter-model-tests ]; then
    run_flutter_model_tests
    exit 0
fi

if [ "$MODE" = flutter-peer-presentation ]; then
    run_flutter_peer_presentation
    exit 0
fi

fail "unknown verifier-VM mode: $MODE"
