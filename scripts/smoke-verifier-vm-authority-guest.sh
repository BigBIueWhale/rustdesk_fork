#!/usr/bin/env bash
set -euo pipefail
umask 077

ENGINE_COMPOSITOR_ONLY=0
RUST_TEST_COMMAND=()
ANDROID_STORAGE_TESTS=0
LINUX_RECEIVER_PROFILE=focused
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
    12:--android-owner-tests)
        MODE=android-owner-tests
        ;;
    13:--android-peer-build)
        case "${13}" in
            --linux-service-build) ;;
            --linux-service-artifact-build) SERVICE_ARTIFACT_ONLY=1 ;;
            *) exit 2 ;;
        esac
        MODE=android-peer-build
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
readonly RUST_TEST_COMMAND
readonly DOCKER_ARCHIVE=$1
readonly ENTRY_PREFLIGHT=$2
readonly GIT_PACKAGE=/mnt/rustdesk-verifier-inputs/git.deb
readonly EXPECTED_VERSION=$3
readonly EXPECTED_SIZE=$4
readonly EXPECTED_SHA256=$5
readonly EXPECTED_KERNEL_RELEASE=$6
readonly EXPECTED_ROOT_UUID=$7
readonly MODE
readonly LINUX_RECEIVER_COMMIT=${9:-} LINUX_RECEIVER_TREE=${10:-} \
    LINUX_RECEIVER_MANIFEST_SHA256=${11:-} LINUX_RECEIVER_HARNESS_COMMIT=${12:-}
readonly RUST_TEST_SOURCE_ARCHIVE=${9:-}
readonly RUST_TEST_SOURCE_ARCHIVE_SHA256=${12:-}
readonly ANDROID_OWNER_SOURCE_ARCHIVE=${9:-}
readonly ANDROID_OWNER_SOURCE_ARCHIVE_SHA256=${12:-}
readonly ANDROID_EMULATOR_SOURCE_ARCHIVE=${9:-}
readonly ANDROID_EMULATOR_SOURCE_COMMIT=${10:-}
readonly ANDROID_EMULATOR_SOURCE_TREE=${11:-}
readonly ANDROID_EMULATOR_SOURCE_ARCHIVE_SHA256=${12:-}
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
ANDROID_ARTIFACT_OUTPUT_MOUNTED=0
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
    local runtime=/usr/local/lib/rustdesk-receiver-fixture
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
    printf 'LINUX_SERVICE_RECEIVER_VM=pass harness=%s manifest=%s source=readonly network=none docker=retired cleanup=joined\n' \
        "$LINUX_RECEIVER_HARNESS_COMMIT" "$LINUX_RECEIVER_MANIFEST_SHA256"
}

# What protects the host: its sockets, and the queue that admits a VM only while memory and disk are free.
run_harness_tests() {
    local test
    stop_docker_authority
    for test in test-vm-artifact-cache.py "test-vm-host-network.py" "test-vm-storage-watch.py $VERIFY_REPO/scripts/vm-transient-storage.py"; do
        # shellcheck disable=SC2086 -- the last one takes an argument.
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

run_libyuv_port_tests() {
    local work work_id load_output inspect status=0 source_before
    local output=$ROOT/$MODE.out source program
    # The fixture compiles the whole library four times and needs 6 GiB of memory.
    local memory=6442450944 cpus=4 pids=256 file_limit=268435456
    local archive=/mnt/rustdesk-verifier-inputs/deb-builder.docker.tar.gz
    local image_id=$DEB_BUILDER_IMAGE_ID image_config=$DEB_BUILDER_CONFIG_ID role=deb-builder
    local -a component_sources sources mounts=() image_arguments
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
    [ "$(grep -Ec '^libyuv port: ok functions=[0-9]+ identical_shapes=[0-9]+ overflows_before=[0-9]+ overflows_after=0 null_writes_before=4 null_writes_after=0 arch=x64$' "$output")" -eq 1 ] \
        && [ "$(grep -c '^LIBYUV_PORT_COMPILER=g++-8 ' "$output")" -eq 1 ] \
        && [ "$(wc -l <"$output")" -eq 2 ] || { cat "$output" >&2; fail 'libyuv port result differs'; }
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
    printf 'LIBYUV_PORT_TESTS_VM=pass uid=4000 gid=4000 caps=none nnp=yes image=%s avx2=%s avx512bw=%s source=readonly network=none docker=retired scratch=retired cleanup=joined\n' \
        "$image_config" "$(grep -qw avx2 /proc/cpuinfo && echo yes || echo no)" "$(grep -qw avx512bw /proc/cpuinfo && echo yes || echo no)"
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
    local builder_archive=$inputs/build-images/android-builder.docker.tar.gz
    local gradle_home=$inputs/gradle-home
    local staged_gradle_home=$ROOT/android-owner-gradle-home
    local load_output

    [ "$(sha256sum <"$ANDROID_OWNER_SOURCE_ARCHIVE")" = "$ANDROID_OWNER_SOURCE_ARCHIVE_SHA256  -" ] \
        || fail 'the source for the Android owner tests differs'
    mkdir "$source_root"
    tar -xf "$ANDROID_OWNER_SOURCE_ARCHIVE" --no-same-owner --no-same-permissions \
        -C "$source_root" \
        || fail 'cannot extract the exact Android owner-state source archive'
    chown -R 1000:1000 "$source_root"
    mkdir "$inputs"
    mount -t virtiofs -o ro,nodev,nosuid,noexec rustdesk-sealed-inputs "$inputs" \
        || fail 'cannot mount the sealed Android owner-state input authority'
    SEALED_INPUTS_MOUNTED=1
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
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" 2>&1 || fail 'the Android owner tests failed'
    "$CLIENT" --host "unix://$SOCK" rm "$CONTAINER_ID" >/dev/null
    CONTAINER_ID=
    stop_docker_authority
    umount "$inputs"
    SEALED_INPUTS_MOUNTED=0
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
        --user 1000:1000 --pids-limit=1024 --memory=6g --memory-swap=6g --cpus=4 \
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
        --env CARGO_BUILD_JOBS=2 --env CARGO_PROFILE_DEV_DEBUG=0 --env CARGO_PROFILE_TEST_DEBUG=0 \
        --mount "type=bind,source=$source_root,target=/work,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$inputs,target=/online,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$target,target=/smoke-target,bind-recursive=disabled" \
        --workdir /work "$DEV_CHECK_IMAGE_CONFIG_ID" \
        /bin/bash --noprofile --norc /work/scripts/smoke-server-stage.sh cm-file-build)"
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'CM file build container identity is malformed'
    inspect="$("$CLIENT" --host "unix://$SOCK" inspect --format \
        '{{.HostConfig.NetworkMode}}|{{.HostConfig.ReadonlyRootfs}}|{{.Config.User}}|{{.HostConfig.Memory}}|{{.HostConfig.MemorySwap}}|{{.HostConfig.NanoCpus}}|{{.HostConfig.PidsLimit}}|{{json .HostConfig.CapDrop}}|{{json .HostConfig.SecurityOpt}}|{{json .HostConfig.PortBindings}}|{{json .HostConfig.Devices}}' "$CONTAINER_ID")"
    [ "$inspect" = 'none|true|1000:1000|6442450944|6442450944|4000000000|1024|["ALL"]|["no-new-privileges","apparmor=docker-default"]|{}|[]' ] \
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
    local build_stage=linux-service-build
    [ "$SERVICE_ARTIFACT_ONLY" -eq 0 ] || build_stage=linux-service-artifact-build
    printf '%s\n' 727573746465736b2d73657276657231 > "$ROOT/service-check.machine-id"
    chown 1000:1000 "$ROOT/service-check.machine-id"
    chmod 0400 "$ROOT/service-check.machine-id"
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
        --user 1000:1000 --pids-limit=1024 --memory=6g --memory-swap=6g --cpus=2 \
        --ulimit nofile=8192:8192 --ulimit core=0:0 \
        --cap-drop=ALL --security-opt=no-new-privileges --security-opt=apparmor=docker-default \
        --tmpfs /tmp:rw,exec,nosuid,nodev,mode=1777,size=2g \
        --env HOME=/tmp/android-peer-build --env CARGO_HOME=/tmp/smoke-cargo-home \
        --env CARGO_TARGET_DIR=/smoke-target --env CARGO_INCREMENTAL=0 --env CARGO_BUILD_JOBS=2 \
        --env CARGO_PROFILE_DEV_DEBUG=0 \
        --env CARGO_NET_OFFLINE=true --env CARGO_NET_RETRY=0 \
        --env "RUSTUP_TOOLCHAIN=${RUST_VERSION}.0-x86_64-unknown-linux-gnu" \
        --env "SMOKE_EXPECTED_RUSTUP_TOOLCHAIN=${RUST_VERSION}.0-x86_64-unknown-linux-gnu" \
        --env "SMOKE_EXPECTED_VENDOR_CLOSURE_SHA256=$SHA256_CARGO_VENDOR_CLOSURE_V1" \
        --env "SMOKE_EXPECTED_VENDOR_CONFIG_SHA256=$SHA256_CARGO_VENDOR_CONFIG" \
        --mount "type=bind,source=$source_root,target=/work,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$inputs,target=/online,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$target,target=/smoke-target,bind-recursive=disabled" \
        --mount "type=bind,source=$ROOT/service-check.machine-id,target=/etc/machine-id,readonly,bind-recursive=disabled" \
        --workdir /work "$DEV_CHECK_IMAGE_CONFIG_ID" \
        /bin/bash --noprofile --norc /work/scripts/smoke-server-stage.sh "$build_stage")"
    [[ "$CONTAINER_ID" =~ ^[0-9a-f]{64}$ ]] || fail 'Android peer build container ID is malformed'
    "$CLIENT" --host "unix://$SOCK" start --attach "$CONTAINER_ID" 2>&1 \
        | /usr/bin/tee "$output" || status=$?
    [ "$status" -eq 0 ] && [ "$(stat -c '%s' -- "$output")" -le 4194304 ] \
        || { tail -n 200 "$output" >&2; fail "Android peer build failed: $status"; }
    [ "$(grep -Fc 'ANDROID_PEER_BUILD=pass server=production auth=cpace source=x11-changing files=7 network=none' "$output")" -eq 1 ] \
        || fail 'Android peer build receipt differs'
    if [ "$SERVICE_ARTIFACT_ONLY" -eq 1 ]; then
        [ "$(grep -Fxc 'LINUX_SERVICE_ARTIFACT_BUILD=pass files=7 product=not-run' "$output")" -eq 1 ] \
            || fail 'Linux service artifact-only build result differs'
    else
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
    if [ "$RUST_AUDIT_VENDOR_MOUNTED" -eq 1 ]; then
        umount "$ROOT/rust-audit-source/online/cargo-vendor" 2>/dev/null || status=1
        RUST_AUDIT_VENDOR_MOUNTED=0
    fi
    if [ "$ANDROID_ARTIFACT_OUTPUT_MOUNTED" -eq 1 ]; then
        umount /mnt/rustdesk-android-artifact-output 2>/dev/null || status=1
        ANDROID_ARTIFACT_OUTPUT_MOUNTED=0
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
[[ "$EXPECTED_KERNEL_RELEASE" =~ ^[0-9]+\.[0-9]+\.[0-9]+-[0-9]+-cloud-amd64$ ]] \
    || fail 'kernel-release pin is malformed'
[[ "$EXPECTED_ROOT_UUID" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]] \
    || fail 'root-filesystem UUID pin is malformed'
[ "$(uname -r)" = "$EXPECTED_KERNEL_RELEASE" ] \
    || fail 'running guest kernel release differs'
expected_cmdline="root=UUID=$EXPECTED_ROOT_UUID rw rootfstype=ext4 rootwait console=ttyS0,115200n8 rustdesk.verifier_vm=1 systemd.mask=systemd-networkd-wait-online.service systemd.mask=ssh.service systemd.mask=ssh.socket"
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
provision_git_runtime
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
if [ "$MODE" = rust-tests ] || [ "$MODE" = android-owner-tests ] || [ "$MODE" = android-peer-build ] || [ "$MODE" = cm-file-replay ] || [ "$MODE" = android-emulator-boot ] || [ "$MODE" = rust-audit ] || [ "$MODE" = linux-flutter-engine-prepare ] || [ "$MODE" = linux-flutter-engine-build ] || [ "$MODE" = linux-service-receiver-tests ]; then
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





if [ "$MODE" = rust-tests ]; then
    run_rust_tests
    exit 0
fi



if [ "$MODE" = harness-tests ]; then
    run_harness_tests
    exit 0
fi
if [ "$MODE" = libyuv-port-tests ]; then
    run_libyuv_port_tests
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

if [ "$MODE" = android-emulator-boot ]; then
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





fail "unknown verifier-VM mode: $MODE"
