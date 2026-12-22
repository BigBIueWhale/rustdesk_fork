#!/usr/bin/env bash
# scripts/online-fetch.sh — the ONE networked step (R-B10).
#
# The repository is build-oriented and offline-by-construction. This is the only
# script permitted to touch the network; it materializes every resource the repo
# does not embed into ./online/inputs/ or the private verifier-VM input cache (both
# git-ignored, NOT vendored — pinning != vendoring, R-R1), each verified against
# its pin in scripts/pins.env. Explicit maintenance trials live outside that
# canonical closure under ./online/candidates/ and cannot become build inputs.
# Any mismatch aborts fail-closed. The build scripts then run with the network
# namespace removed (--network=none) and refuse to run if ./online/inputs is
# incomplete or any SHA fails.
#
# This reconciles R-R1's "pinning != vendoring" with the offline build: the bulky
# pinned world is CACHED, not committed — re-creatable from pins.env and
# re-verifiable, never trusted from the network at build time.
#
# Run order (R-B10): acquire the authenticated VM bootstrap inputs once, then
# online-fetch.sh launches the sole networked transaction in a disposable
# ordinary-user QEMU VM. Only that guest owns a NIC and its Docker/BuildKit
# daemons; build-* remains networkless and each creating transaction owns
# its exact terminal cleanup.
#
# R-B12 requires each first pin to be audited, and recorded in pins.env with its
# provenance and class, BEFORE this script may fetch it. The fixed-archive transaction
# rejects SHA_PENDING, wrong lengths, and wrong digests before publication.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/lib.sh
source "$SCRIPT_DIR/lib.sh"
load_pins

# R-S11dh bootstrap is deliberately dispatched before any Docker client, socket,
# context, or configuration is inspected. These are inert VM inputs, not a host
# Docker transaction: exact HTTPS bytes enter current-user-private harness state,
# and only the disposable acquisition guest may execute the package or Docker bytes.
acquire_verifier_vm_inputs() {
    [ "$#" -eq 0 ] || die "--verifier-vm-inputs takes no arguments"
    local uid gid state_root vm_root transaction transaction_id staging=
    local image_name image_path docker_name docker_path buildx_name buildx_path
    local buildkit_name buildkit_path
    local git_name git_path
    local virtiofsd_name virtiofsd_path
    uid="$(/usr/bin/id -u)"
    gid="$(/usr/bin/id -g)"
    [ "$uid" -ne 0 ] || die "verifier-VM input acquisition refuses root"
    [ "$gid" -ne 0 ] || die "verifier-VM input acquisition refuses a root primary group"
    for tool in /usr/bin/chmod /usr/bin/curl /usr/bin/env /usr/bin/install /usr/bin/ln /usr/bin/mktemp \
        /usr/bin/rm /usr/bin/rmdir /usr/bin/sha256sum /usr/bin/sha512sum /usr/bin/stat; do
        [ -f "$tool" ] && [ ! -L "$tool" ] && [ -x "$tool" ] \
            || die "verifier-VM acquisition tool is unavailable: $tool"
        [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$tool")" = "0:0:755:1" ] \
            || die "verifier-VM acquisition tool metadata changed: $tool"
    done
    state_root="$PROJECT_STORAGE/.harness-state"
    vm_root="$state_root/verifier-vm"
    if [ -e "$vm_root" ] || [ -L "$vm_root" ]; then
        [ -d "$vm_root" ] && [ ! -L "$vm_root" ] \
            || die "verifier-VM input root is not one real directory"
        [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$vm_root")" = "$uid:$gid:700" ] \
            || die "verifier-VM input root is not current-user/current-group mode 0700"
    else
        /usr/bin/install -d -m 0700 -- "$vm_root"
    fi
    transaction="$(/usr/bin/mktemp -d "$vm_root/acquire.XXXXXXXXXX")" \
        || die "cannot create the private verifier-VM acquisition transaction"
    transaction_id="$(/usr/bin/stat -c '%d:%i' -- "$transaction")"
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$transaction")" = "$uid:$gid:700" ] \
        || die "verifier-VM acquisition transaction has unexpected metadata"

    cleanup_verifier_vm_acquisition() {
        local status=$?
        trap - EXIT HUP INT TERM
        if [ -n "$staging" ] && { [ -e "$staging" ] || [ -L "$staging" ]; }; then
            if [ -f "$staging" ] && [ ! -L "$staging" ] \
               && [ "$(/usr/bin/stat -c '%u:%g:%h' -- "$staging" 2>/dev/null)" = "$uid:$gid:1" ]; then
                /usr/bin/rm -f -- "$staging" || status=1
            else
                printf '[harness:FATAL] refusing ambiguous verifier-VM staging cleanup: %s\n' \
                    "$staging" >&2
                status=1
            fi
        fi
        if [ -d "$transaction" ] && [ ! -L "$transaction" ] \
           && [ "$(/usr/bin/stat -c '%d:%i' -- "$transaction" 2>/dev/null)" = "$transaction_id" ]; then
            /usr/bin/rmdir -- "$transaction" || status=1
        else
            printf '[harness:FATAL] verifier-VM acquisition transaction identity changed: %s\n' \
                "$transaction" >&2
            status=1
        fi
        exit "$status"
    }
    trap cleanup_verifier_vm_acquisition EXIT
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM

    acquire_verifier_vm_file() {
        [ "$#" -eq 6 ] || die "internal verifier-VM acquisition argument error"
        local label=$1 url=$2 destination=$3 expected_size=$4 algorithm=$5 expected_digest=$6
        local observed_digest metadata
        case "$expected_size" in 0|*[!0-9]*|'') die "$label size pin is malformed" ;; esac
        case "$algorithm" in
            sha256)
                [[ "$expected_digest" =~ ^[0-9a-f]{64}$ ]] \
                    || die "$label SHA-256 pin is malformed"
                ;;
            sha512)
                [[ "$expected_digest" =~ ^[0-9a-f]{128}$ ]] \
                    || die "$label SHA-512 pin is malformed"
                ;;
            *) die "$label digest algorithm is unsupported" ;;
        esac
        if [ -e "$destination" ] || [ -L "$destination" ]; then
            [ -f "$destination" ] && [ ! -L "$destination" ] \
                || die "$label cache path is not one real file"
            metadata="$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$destination")"
            [ "$metadata" = "$uid:$gid:400:1:$expected_size" ] \
                || die "$label cached metadata differs"
            observed_digest="$("/usr/bin/${algorithm}sum" "$destination")"
            [ "${observed_digest%% *}" = "$expected_digest" ] \
                || die "$label cached digest differs"
            log "$label already cached and authenticated"
            return 0
        fi
        staging="$(/usr/bin/mktemp "$transaction/input.XXXXXXXXXX")" \
            || die "cannot allocate $label staging file"
        /usr/bin/env -i PATH=/usr/bin:/bin LC_ALL=C \
            /usr/bin/curl --disable --proto '=https' --tlsv1.2 \
                --fail --silent --show-error --location \
                --max-time 1800 --speed-time 60 --speed-limit 1024 \
                --max-filesize "$expected_size" --output "$staging" "$url" \
            || die "$label download failed"
        [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$staging")" \
          = "$uid:$gid:600:1:$expected_size" ] \
            || die "$label staged metadata differs"
        observed_digest="$("/usr/bin/${algorithm}sum" "$staging")"
        [ "${observed_digest%% *}" = "$expected_digest" ] \
            || die "$label staged digest differs"
        /usr/bin/chmod 0400 -- "$staging"
        /usr/bin/ln -- "$staging" "$destination" \
            || die "$label no-clobber publication failed"
        /usr/bin/rm -- "$staging"
        staging=
        [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$destination")" \
          = "$uid:$gid:400:1:$expected_size" ] \
            || die "$label published metadata differs"
        observed_digest="$("/usr/bin/${algorithm}sum" "$destination")"
        [ "${observed_digest%% *}" = "$expected_digest" ] \
            || die "$label published digest differs"
        log "$label authenticated and published"
    }

    image_name="debian-12-genericcloud-amd64-${DEBIAN_SYSTEMD_SMOKE_IMAGE_BUILD}.qcow2"
    image_path="$vm_root/$image_name"
    docker_name="docker-${VERIFIER_VM_DOCKER_VERSION}.tgz"
    docker_path="$vm_root/$docker_name"
    buildx_name="buildx-v${VERIFIER_VM_BUILDX_VERSION}.linux-amd64"
    buildx_path="$vm_root/$buildx_name"
    buildkit_name="buildkit-v${VERIFIER_VM_BUILDKIT_VERSION}.linux-amd64.tar.gz"
    buildkit_path="$vm_root/$buildkit_name"
    git_name="git_${VERIFIER_VM_GIT_PACKAGE_FILENAME_VERSION}_amd64.deb"
    git_path="$vm_root/$git_name"
    virtiofsd_name="virtiofsd_${VERIFIER_VM_VIRTIOFSD_PACKAGE_VERSION}_amd64.deb"
    virtiofsd_path="$vm_root/$virtiofsd_name"
    acquire_verifier_vm_file \
        "Debian verifier-VM base" \
        "https://cloud.debian.org/images/cloud/bookworm/${DEBIAN_SYSTEMD_SMOKE_IMAGE_BUILD}/$image_name" \
        "$image_path" "$SIZE_DEBIAN_SYSTEMD_SMOKE_IMAGE" sha512 \
        "$SHA512_DEBIAN_SYSTEMD_SMOKE_IMAGE"
    acquire_verifier_vm_file \
        "Docker verifier-VM static bundle" \
        "https://download.docker.com/linux/static/stable/x86_64/$docker_name" \
        "$docker_path" "$SIZE_VERIFIER_VM_DOCKER_STATIC" sha256 \
        "$SHA256_VERIFIER_VM_DOCKER_STATIC"
    acquire_verifier_vm_file \
        "Buildx verifier-VM CLI plugin" \
        "https://github.com/docker/buildx/releases/download/v${VERIFIER_VM_BUILDX_VERSION}/$buildx_name" \
        "$buildx_path" "$SIZE_VERIFIER_VM_BUILDX" sha256 \
        "$SHA256_VERIFIER_VM_BUILDX"
    acquire_verifier_vm_file \
        "BuildKit verifier-VM daemon bundle" \
        "https://github.com/moby/buildkit/releases/download/v${VERIFIER_VM_BUILDKIT_VERSION}/$buildkit_name" \
        "$buildkit_path" "$SIZE_VERIFIER_VM_BUILDKIT" sha256 \
        "$SHA256_VERIFIER_VM_BUILDKIT"
    acquire_verifier_vm_file \
        "Git verifier-VM runtime package" \
        "https://deb.debian.org/debian/pool/main/g/git/$git_name" \
        "$git_path" "$SIZE_VERIFIER_VM_GIT_PACKAGE" sha256 \
        "$SHA256_VERIFIER_VM_GIT_PACKAGE"
    acquire_verifier_vm_file \
        "virtiofsd verifier-VM device backend" \
        "https://archive.ubuntu.com/ubuntu/pool/universe/r/rust-virtiofsd/$virtiofsd_name" \
        "$virtiofsd_path" "$SIZE_VERIFIER_VM_VIRTIOFSD_PACKAGE" sha512 \
        "$SHA512_VERIFIER_VM_VIRTIOFSD_PACKAGE"
    [ "$(/usr/bin/sha256sum "$virtiofsd_path" | /usr/bin/awk '{print $1}')" \
      = "$SHA256_VERIFIER_VM_VIRTIOFSD_PACKAGE" ] \
        || die "virtiofsd verifier-VM device backend SHA-256 differs"
    log "verifier-VM inputs ready: $vm_root"
    cleanup_verifier_vm_acquisition
}

if [ "${1:-}" = "--verifier-vm-inputs" ]; then
    [ "$#" -eq 1 ] || die "--verifier-vm-inputs takes no arguments"
    acquire_verifier_vm_inputs
    exit 0
fi

# Every non-bootstrap operation crosses one executable acquisition-VM boundary.
# A caller cannot opt into the inner implementation with an environment flag:
# the inner entry independently requires the exact direct-boot command line,
# root-authored daemon generation, source identity, NIC, one atomic virtiofs
# cache mount, and two narrow 9p mounts before it inspects the guest Docker socket.
if [ "${RUSTDESK_ONLINE_FETCH_VM_GUEST:-}" != 1 ]; then
    exec "$SCRIPT_DIR/online-fetch-vm.sh" "$@"
fi
"$SCRIPT_DIR/verify-online-fetch-vm-entry.sh"
ONLINE_FETCH_VM_AUTHORITY_PROBE=0
if [ "${1:-}" = --vm-authority-probe ]; then
    [ "$#" -eq 1 ] || die "--vm-authority-probe takes no arguments"
    ONLINE_FETCH_VM_AUTHORITY_PROBE=1
fi
readonly ONLINE_FETCH_VM_AUTHORITY_PROBE

readonly DOCKER_BIN=/usr/bin/docker
readonly BUILDX_SOURCE=/opt/rustdesk-online-fetch-vm/docker-buildx
readonly GIT_RUNTIME_ROOT=/opt/rustdesk-online-fetch-git
readonly GIT_BIN=$GIT_RUNTIME_ROOT/usr/bin/git
readonly GIT_EXEC_PATH=$GIT_RUNTIME_ROOT/usr/lib/git-core
readonly GIT_TEMPLATE_DIR=$GIT_RUNTIME_ROOT/usr/share/git-core/templates
readonly TAR_BIN=/usr/bin/tar
readonly FLOCK_BIN=/usr/bin/flock
readonly FIXED_ARCHIVE_HELPER="$SCRIPT_DIR/online-fixed-archive-output.py"
readonly ANDROID_EMULATOR_DISCOVERY_HELPER="$SCRIPT_DIR/discover-android-emulator-inputs.py"
readonly RUST_ANDROID_X86_DISCOVERY_HELPER="$SCRIPT_DIR/discover-rust-android-x86-input.py"
readonly CARGO_VENDOR_OUTPUT_HELPER="$SCRIPT_DIR/online-cargo-vendor-output.py"
readonly WINDOWS_ENGINE_OUTPUT_HELPER="$SCRIPT_DIR/online-windows-engine-output.py"
readonly FLUTTER_PUB_CACHE_OUTPUT_HELPER="$SCRIPT_DIR/online-flutter-pub-cache-output.py"
readonly WIX_NUGET_RETIRE_HELPER="$SCRIPT_DIR/online-wix-nuget-retire.py"
readonly VS_LAYOUT_HELPER="$SCRIPT_DIR/windows-vs-layout.py"
readonly VS_LAYOUT_MANIFEST="$SCRIPT_DIR/windows-vs-layout.tsv"
readonly VS_LAYOUT_RECORD="$SCRIPT_DIR/windows-vs-layout-record.tsv"
readonly RETIRED_ONLINE_INPUT_ROOT="$ONLINE_STATE_ROOT/retired"
readonly ONLINE_CANDIDATE_ROOT="$ONLINE_STATE_ROOT/candidates"
readonly WINDOWS_EVALUATION_ROOT="$ONLINE_CANDIDATE_ROOT/windows-evaluation"
readonly NEXT_RUST_ROOT="$ONLINE_CANDIDATE_ROOT/rust-next"
readonly ANDROID_EMULATOR_CANDIDATE_ROOT="$ONLINE_CANDIDATE_ROOT/android-emulator"
readonly VCPKG_FIXED_ARCHIVE_MANIFEST="$REPO_ROOT/res/vcpkg/libvpx/fixed-archive-acquisition-v1.txt"
readonly FLUTTER_PEER_PACKAGE_MANIFEST="$SCRIPT_DIR/smoke-xvfb-packages.tsv"
readonly FLUTTER_PEER_ATSPI_PACKAGE_MANIFEST="$SCRIPT_DIR/smoke-atspi-packages.tsv"
readonly ONLINE_FETCH_DOCKER_HOST=unix:///var/run/docker.sock
readonly ONLINE_FETCH_BUILDKIT_ENDPOINT=unix:///run/rustdesk-online-fetch-buildkit/buildkitd.sock
readonly ONLINE_FETCH_BUILDX_BUILDER=rustdesk-online-fetch
readonly ONLINE_FETCH_UID="$(/usr/bin/id -u)"
readonly ONLINE_FETCH_GID="$(/usr/bin/id -g)"
[ "$ONLINE_STATE_ROOT" = "$REPO_ROOT/online" ] \
    && [ "$ONLINE_DIR" = "$ONLINE_STATE_ROOT/inputs" ] \
    || die "online-fetch cache layout differs from the one supported state-root/inputs model"
[ "$ONLINE_FETCH_UID" -ne 0 ] || die "online-fetch refuses host or container-root execution"
[ "$ONLINE_FETCH_GID" -ne 0 ] || die "online-fetch refuses a root primary group"
[ -x "$DOCKER_BIN" ] || die "trusted Docker client is unavailable: $DOCKER_BIN"
[ "$(stat -c '%u:%g:%a:%h' -- "$DOCKER_BIN")" = "0:0:755:1" ] \
    || die "trusted Docker client metadata changed"
[ -f "$BUILDX_SOURCE" ] && [ ! -L "$BUILDX_SOURCE" ] && [ -x "$BUILDX_SOURCE" ] \
    && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$BUILDX_SOURCE")" = \
         "0:0:555:1:$SIZE_VERIFIER_VM_BUILDX" ] \
    || die "trusted Buildx source metadata changed"
[ "$(/usr/bin/sha256sum "$BUILDX_SOURCE" | /usr/bin/awk '{print $1}')" = \
  "$SHA256_VERIFIER_VM_BUILDX" ] \
    || die "trusted Buildx source bytes changed"
[ -x "$GIT_BIN" ] || die "trusted Git client is unavailable: $GIT_BIN"
[ "$(/usr/bin/stat -c '%u:%g:%a' -- "$GIT_RUNTIME_ROOT")" = "0:0:555" ] \
    || die "trusted Git runtime root metadata changed"
[ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$GIT_BIN")" = \
  "0:0:555:1:$SIZE_VERIFIER_VM_GIT_BINARY" ] \
    || die "trusted Git client metadata changed"
[ "$(/usr/bin/sha256sum "$GIT_BIN" | /usr/bin/awk '{print $1}')" = \
  "$SHA256_VERIFIER_VM_GIT_BINARY" ] \
    || die "trusted Git client bytes changed"
[ -d "$GIT_EXEC_PATH" ] && [ ! -L "$GIT_EXEC_PATH" ] \
    && [ -d "$GIT_TEMPLATE_DIR" ] && [ ! -L "$GIT_TEMPLATE_DIR" ] \
    || die "trusted Git runtime layout changed"
[ -x "$TAR_BIN" ] || die "trusted tar client is unavailable: $TAR_BIN"
[ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$TAR_BIN")" = "0:0:755:1" ] \
    || die "trusted tar client metadata changed"
[ -x "$FLOCK_BIN" ] || die "trusted flock client is unavailable: $FLOCK_BIN"
[ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$FLOCK_BIN")" = "0:0:755:1" ] \
    || die "trusted flock client metadata changed"
[ -S /var/run/docker.sock ] || die "the fixed local Docker socket is unavailable"
case "${DOCKER_HOST:-$ONLINE_FETCH_DOCKER_HOST}" in
    "$ONLINE_FETCH_DOCKER_HOST") ;;
    *) die "online-fetch must use the fixed local Docker endpoint" ;;
esac
for variable in DOCKER_CONFIG DOCKER_CONTEXT DOCKER_CERT_PATH DOCKER_TLS_VERIFY DOCKER_TLS; do
    [ -z "${!variable+x}" ] || die "$variable must not influence online acquisition"
done

readonly -a FIXED_ARCHIVE_ARGS=(
    --entry
    "android-cmdline-tools.zip"
    "https://dl.google.com/android/repository/commandlinetools-linux-${ANDROID_CMDLINE_TOOLS_BUILD}_latest.zip"
    "$SIZE_ANDROID_CMDLINE_TOOLS"
    "$SHA256_ANDROID_CMDLINE_TOOLS"
    "dl.google.com"
    --entry
    "android-ndk-${ANDROID_NDK_VERSION}.zip"
    "https://dl.google.com/android/repository/android-ndk-${ANDROID_NDK_VERSION}-linux.zip"
    "$SIZE_ANDROID_NDK_R28C"
    "$SHA256_ANDROID_NDK_R28C"
    "dl.google.com"
    --entry
    "flutter-${FLUTTER_VERSION}.tar.xz"
    "https://storage.googleapis.com/flutter_infra_release/releases/stable/linux/flutter_linux_${FLUTTER_VERSION}-stable.tar.xz"
    "$SIZE_FLUTTER_LINUX"
    "$SHA256_FLUTTER_LINUX"
    "storage.googleapis.com"
    --entry
    "flutter-windows-${FLUTTER_VERSION}.zip"
    "https://storage.googleapis.com/flutter_infra_release/releases/stable/windows/flutter_windows_${FLUTTER_VERSION}-stable.zip"
    "$SIZE_FLUTTER_WINDOWS"
    "$SHA256_FLUTTER_WINDOWS"
    "storage.googleapis.com"
    --entry
    "frb-${FLUTTER_RUST_BRIDGE_VERSION}.tar.gz"
    "https://github.com/fzyzcjy/flutter_rust_bridge/archive/refs/tags/v${FLUTTER_RUST_BRIDGE_VERSION}.tar.gz"
    "$SIZE_FRB_1_80_1"
    "$SHA256_FRB_1_80_1"
    "github.com,codeload.github.com,release-assets.githubusercontent.com,objects.githubusercontent.com"
    --entry
    "llvm-${LLVM_VERSION}.tar.xz"
    "https://github.com/llvm/llvm-project/releases/download/llvmorg-${LLVM_VERSION}/clang+llvm-${LLVM_VERSION}-x86_64-linux-gnu-ubuntu-18.04.tar.xz"
    "$SIZE_LLVM_15_0_6"
    "$SHA256_LLVM_15_0_6"
    "github.com,release-assets.githubusercontent.com,objects.githubusercontent.com"
    --entry
    "llvm-windows-${LLVM_VERSION}.exe"
    "https://github.com/llvm/llvm-project/releases/download/llvmorg-${LLVM_VERSION}/LLVM-${LLVM_VERSION}-win64.exe"
    "$SIZE_LLVM_WIN_15_0_6"
    "$SHA256_LLVM_WIN_15_0_6"
    "github.com,release-assets.githubusercontent.com,objects.githubusercontent.com"
    --entry
    "olefile-${OLEFILE_VERSION}-py2.py3-none-any.whl"
    "https://files.pythonhosted.org/packages/17/d3/b64c356a907242d719fc668b71befd73324e47ab46c8ebbbede252c154b2/olefile-${OLEFILE_VERSION}-py2.py3-none-any.whl"
    "$SIZE_OLEFILE_0_47"
    "$SHA256_OLEFILE_0_47"
    "files.pythonhosted.org"
    --entry
    "python-windows-${PYTHON_VERSION}.exe"
    "https://www.python.org/ftp/python/${PYTHON_VERSION}/python-${PYTHON_VERSION}-amd64.exe"
    "$SIZE_PYTHON_WIN_3_11_9"
    "$SHA256_PYTHON_WIN_3_11_9"
    "www.python.org,python.org"
    --entry
    "rust-${RUST_VERSION}.tar.xz"
    "https://static.rust-lang.org/dist/rust-${RUST_VERSION}.0-x86_64-unknown-linux-gnu.tar.xz"
    "$SIZE_RUST_1_75"
    "$SHA256_RUST_1_75"
    "static.rust-lang.org"
    --entry
    "rust-std-${RUST_VERSION}-aarch64-linux-android.tar.xz"
    "https://static.rust-lang.org/dist/2023-12-28/rust-std-${RUST_VERSION}.0-aarch64-linux-android.tar.xz"
    "$SIZE_RUST_STD_ANDROID_1_75"
    "$SHA256_RUST_STD_ANDROID_1_75"
    "static.rust-lang.org"
    --entry
    "vcpkg-${VCPKG_BASELINE}.tar.gz"
    "https://github.com/microsoft/vcpkg/archive/${VCPKG_BASELINE}.tar.gz"
    "$SIZE_VCPKG_120DEAC3"
    "$SHA256_VCPKG_120DEAC3"
    "github.com,codeload.github.com,release-assets.githubusercontent.com,objects.githubusercontent.com"
    --entry
    "win/Git-2.45.2-64-bit.exe"
    "https://github.com/git-for-windows/git/releases/download/v2.45.2.windows.1/Git-2.45.2-64-bit.exe"
    "$SIZE_GIT_WIN_2_45_2"
    "$SHA256_GIT_WIN_2_45_2"
    "github.com,release-assets.githubusercontent.com,objects.githubusercontent.com"
    --entry
    "win/rust-${RUST_VERSION}.0-x86_64-pc-windows-msvc.msi"
    "https://static.rust-lang.org/dist/rust-${RUST_VERSION}.0-x86_64-pc-windows-msvc.msi"
    "$SIZE_RUST_MSVC_1_75"
    "$SHA256_RUST_MSVC_1_75"
    "static.rust-lang.org"
)

readonly -a RUST_TEST_FIXED_ARCHIVE_ARGS=(
    --entry
    "rust-${RUST_VERSION}.tar.xz"
    "https://static.rust-lang.org/dist/rust-${RUST_VERSION}.0-x86_64-unknown-linux-gnu.tar.xz"
    "$SIZE_RUST_1_75"
    "$SHA256_RUST_1_75"
    "static.rust-lang.org"
)
readonly -a FLUTTER_TEST_FIXED_ARCHIVE_ARGS=(
    --entry
    "flutter-${FLUTTER_VERSION}.tar.xz"
    "https://storage.googleapis.com/flutter_infra_release/releases/stable/linux/flutter_linux_${FLUTTER_VERSION}-stable.tar.xz"
    "$SIZE_FLUTTER_LINUX"
    "$SHA256_FLUTTER_LINUX"
    "storage.googleapis.com"
    --entry
    "llvm-${LLVM_VERSION}.tar.xz"
    "https://github.com/llvm/llvm-project/releases/download/llvmorg-${LLVM_VERSION}/clang+llvm-${LLVM_VERSION}-x86_64-linux-gnu-ubuntu-18.04.tar.xz"
    "$SIZE_LLVM_15_0_6"
    "$SHA256_LLVM_15_0_6"
    "github.com,release-assets.githubusercontent.com,objects.githubusercontent.com"
    --entry
    "rust-${RUST_VERSION}.tar.xz"
    "https://static.rust-lang.org/dist/rust-${RUST_VERSION}.0-x86_64-unknown-linux-gnu.tar.xz"
    "$SIZE_RUST_1_75"
    "$SHA256_RUST_1_75"
    "static.rust-lang.org"
)
readonly -a ANDROID_EMULATOR_FIXED_ARCHIVE_ARGS=(
    --entry
    "emulator-linux_x64-${ANDROID_EMULATOR_ARCHIVE_BUILD}.zip"
    "https://dl.google.com/android/repository/emulator-linux_x64-${ANDROID_EMULATOR_ARCHIVE_BUILD}.zip"
    "$SIZE_ANDROID_EMULATOR_LINUX_X64"
    "$SHA256_ANDROID_EMULATOR_LINUX_X64"
    "dl.google.com"
    --entry
    "flutter-maven/flutter_embedding_release-${FLUTTER_ANDROID_MAVEN_VERSION}.jar"
    "https://storage.googleapis.com/download.flutter.io/io/flutter/flutter_embedding_release/${FLUTTER_ANDROID_MAVEN_VERSION}/flutter_embedding_release-${FLUTTER_ANDROID_MAVEN_VERSION}.jar"
    "$SIZE_FLUTTER_ANDROID_EMBEDDING_RELEASE_JAR"
    "$SHA256_FLUTTER_ANDROID_EMBEDDING_RELEASE_JAR"
    "storage.googleapis.com"
    --entry
    "flutter-maven/flutter_embedding_release-${FLUTTER_ANDROID_MAVEN_VERSION}.pom"
    "https://storage.googleapis.com/download.flutter.io/io/flutter/flutter_embedding_release/${FLUTTER_ANDROID_MAVEN_VERSION}/flutter_embedding_release-${FLUTTER_ANDROID_MAVEN_VERSION}.pom"
    "$SIZE_FLUTTER_ANDROID_EMBEDDING_RELEASE_POM"
    "$SHA256_FLUTTER_ANDROID_EMBEDDING_RELEASE_POM"
    "storage.googleapis.com"
    --entry
    "flutter-maven/x86_64_release-${FLUTTER_ANDROID_MAVEN_VERSION}.jar"
    "https://storage.googleapis.com/download.flutter.io/io/flutter/x86_64_release/${FLUTTER_ANDROID_MAVEN_VERSION}/x86_64_release-${FLUTTER_ANDROID_MAVEN_VERSION}.jar"
    "$SIZE_FLUTTER_ANDROID_X86_64_RELEASE_JAR"
    "$SHA256_FLUTTER_ANDROID_X86_64_RELEASE_JAR"
    "storage.googleapis.com"
    --entry
    "flutter-maven/x86_64_release-${FLUTTER_ANDROID_MAVEN_VERSION}.pom"
    "https://storage.googleapis.com/download.flutter.io/io/flutter/x86_64_release/${FLUTTER_ANDROID_MAVEN_VERSION}/x86_64_release-${FLUTTER_ANDROID_MAVEN_VERSION}.pom"
    "$SIZE_FLUTTER_ANDROID_X86_64_RELEASE_POM"
    "$SHA256_FLUTTER_ANDROID_X86_64_RELEASE_POM"
    "storage.googleapis.com"
    --entry
    "x86_64-${ANDROID_EMULATOR_SYSTEM_IMAGE_API}_r${ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE_REVISION}.zip"
    "https://dl.google.com/android/repository/sys-img/android/x86_64-${ANDROID_EMULATOR_SYSTEM_IMAGE_API}_r${ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE_REVISION}.zip"
    "$SIZE_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64"
    "$SHA256_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64"
    "dl.google.com"
    --entry
    "x86_64-36_r02.zip"
    "https://dl.google.com/android/repository/sys-img/android/x86_64-36_r02.zip"
    "$SIZE_ANDROID_16_SYSTEM_IMAGE_X86_64"
    "$SHA256_ANDROID_16_SYSTEM_IMAGE_X86_64"
    "dl.google.com"
)
readonly -a RUST_ANDROID_X86_FIXED_ARCHIVE_ARGS=(
    --entry
    "rust-std-${RUST_VERSION}-x86_64-linux-android.tar.xz"
    "https://static.rust-lang.org/dist/2023-12-28/rust-std-${RUST_VERSION}.0-x86_64-linux-android.tar.xz"
    "$SIZE_RUST_STD_ANDROID_X86_64_1_75"
    "$SHA256_RUST_STD_ANDROID_X86_64_1_75"
    "static.rust-lang.org"
)
readonly -a ANDROID_BUILD_FIXED_ARCHIVE_ARGS=(
    --entry
    "android-cmdline-tools.zip"
    "https://dl.google.com/android/repository/commandlinetools-linux-${ANDROID_CMDLINE_TOOLS_BUILD}_latest.zip"
    "$SIZE_ANDROID_CMDLINE_TOOLS"
    "$SHA256_ANDROID_CMDLINE_TOOLS"
    "dl.google.com"
    --entry
    "android-ndk-${ANDROID_NDK_VERSION}.zip"
    "https://dl.google.com/android/repository/android-ndk-${ANDROID_NDK_VERSION}-linux.zip"
    "$SIZE_ANDROID_NDK_R28C"
    "$SHA256_ANDROID_NDK_R28C"
    "dl.google.com"
    --entry
    "flutter-${FLUTTER_VERSION}.tar.xz"
    "https://storage.googleapis.com/flutter_infra_release/releases/stable/linux/flutter_linux_${FLUTTER_VERSION}-stable.tar.xz"
    "$SIZE_FLUTTER_LINUX"
    "$SHA256_FLUTTER_LINUX"
    "storage.googleapis.com"
    --entry
    "llvm-${LLVM_VERSION}.tar.xz"
    "https://github.com/llvm/llvm-project/releases/download/llvmorg-${LLVM_VERSION}/clang+llvm-${LLVM_VERSION}-x86_64-linux-gnu-ubuntu-18.04.tar.xz"
    "$SIZE_LLVM_15_0_6"
    "$SHA256_LLVM_15_0_6"
    "github.com,release-assets.githubusercontent.com,objects.githubusercontent.com"
    --entry
    "rust-${RUST_VERSION}.tar.xz"
    "https://static.rust-lang.org/dist/rust-${RUST_VERSION}.0-x86_64-unknown-linux-gnu.tar.xz"
    "$SIZE_RUST_1_75"
    "$SHA256_RUST_1_75"
    "static.rust-lang.org"
    --entry
    "rust-std-${RUST_VERSION}-aarch64-linux-android.tar.xz"
    "https://static.rust-lang.org/dist/2023-12-28/rust-std-${RUST_VERSION}.0-aarch64-linux-android.tar.xz"
    "$SIZE_RUST_STD_ANDROID_1_75"
    "$SHA256_RUST_STD_ANDROID_1_75"
    "static.rust-lang.org"
    --entry
    "vcpkg-${VCPKG_BASELINE}.tar.gz"
    "https://github.com/microsoft/vcpkg/archive/${VCPKG_BASELINE}.tar.gz"
    "$SIZE_VCPKG_120DEAC3"
    "$SHA256_VCPKG_120DEAC3"
    "github.com,codeload.github.com,release-assets.githubusercontent.com,objects.githubusercontent.com"
)
readonly -a WIX_NUGET_FIXED_ARCHIVE_ARGS=(
    --entry
    "wix-nuget-packages/wixtoolset.firewall.wixext.${WIX_NUGET_VERSION}.nupkg"
    "https://api.nuget.org/v3-flatcontainer/wixtoolset.firewall.wixext/${WIX_NUGET_VERSION}/wixtoolset.firewall.wixext.${WIX_NUGET_VERSION}.nupkg"
    "$SIZE_WIX_NUGET_FIREWALL"
    "$SHA256_WIX_NUGET_FIREWALL"
    "api.nuget.org"
    --entry
    "wix-nuget-packages/wixtoolset.heat.${WIX_NUGET_VERSION}.nupkg"
    "https://api.nuget.org/v3-flatcontainer/wixtoolset.heat/${WIX_NUGET_VERSION}/wixtoolset.heat.${WIX_NUGET_VERSION}.nupkg"
    "$SIZE_WIX_NUGET_HEAT"
    "$SHA256_WIX_NUGET_HEAT"
    "api.nuget.org"
    --entry
    "wix-nuget-packages/wixtoolset.netfx.wixext.${WIX_NUGET_VERSION}.nupkg"
    "https://api.nuget.org/v3-flatcontainer/wixtoolset.netfx.wixext/${WIX_NUGET_VERSION}/wixtoolset.netfx.wixext.${WIX_NUGET_VERSION}.nupkg"
    "$SIZE_WIX_NUGET_NETFX"
    "$SHA256_WIX_NUGET_NETFX"
    "api.nuget.org"
    --entry
    "wix-nuget-packages/wixtoolset.sdk.${WIX_NUGET_VERSION}.nupkg"
    "https://api.nuget.org/v3-flatcontainer/wixtoolset.sdk/${WIX_NUGET_VERSION}/wixtoolset.sdk.${WIX_NUGET_VERSION}.nupkg"
    "$SIZE_WIX_NUGET_SDK"
    "$SHA256_WIX_NUGET_SDK"
    "api.nuget.org"
    --entry
    "wix-nuget-packages/wixtoolset.ui.wixext.${WIX_NUGET_VERSION}.nupkg"
    "https://api.nuget.org/v3-flatcontainer/wixtoolset.ui.wixext/${WIX_NUGET_VERSION}/wixtoolset.ui.wixext.${WIX_NUGET_VERSION}.nupkg"
    "$SIZE_WIX_NUGET_UI"
    "$SHA256_WIX_NUGET_UI"
    "api.nuget.org"
    --entry
    "wix-nuget-packages/wixtoolset.util.wixext.${WIX_NUGET_VERSION}.nupkg"
    "https://api.nuget.org/v3-flatcontainer/wixtoolset.util.wixext/${WIX_NUGET_VERSION}/wixtoolset.util.wixext.${WIX_NUGET_VERSION}.nupkg"
    "$SIZE_WIX_NUGET_UTIL"
    "$SHA256_WIX_NUGET_UTIL"
    "api.nuget.org"
)
# Type-checking the Windows code on Linux needs the standard library of the Windows target.
readonly -a WINDOWS_CHECK_FIXED_ARCHIVE_ARGS=(
    --entry
    "rust-std-${RUST_VERSION}-x86_64-pc-windows-msvc.tar.xz"
    "https://static.rust-lang.org/dist/2023-12-28/rust-std-${RUST_VERSION}.0-x86_64-pc-windows-msvc.tar.xz"
    "$SIZE_RUST_STD_WINDOWS_1_75"
    "$SHA256_RUST_STD_WINDOWS_1_75"
    "static.rust-lang.org"
)
# A golden Windows image needs this program and the Build Tools layout below.
readonly -a WINDOWS_GOLDEN_FIXED_ARCHIVE_ARGS=(
    --entry
    "win/vcpkg.exe"
    "https://github.com/microsoft/vcpkg-tool/releases/download/${VCPKG_TOOL_VERSION}/vcpkg.exe"
    "$SIZE_VCPKG_TOOL_WINDOWS"
    "$SHA256_VCPKG_TOOL_WINDOWS"
    "github.com,release-assets.githubusercontent.com,objects.githubusercontent.com"
)
# The Windows of the build and test VMs.
# For Linux, for the installer of Windows, and the standard libraries of the systems that we only cross-compile for.
readonly -a NEXT_RUST_ARGS=(
    --entry
    "rust-${NEXT_RUST_VERSION}-x86_64-pc-windows-msvc.msi"
    "https://static.rust-lang.org/dist/${NEXT_RUST_DATE}/rust-${NEXT_RUST_VERSION}-x86_64-pc-windows-msvc.msi"
    "$SIZE_NEXT_RUST_WINDOWS_INSTALLER"
    "$SHA256_NEXT_RUST_WINDOWS_INSTALLER"
    "static.rust-lang.org"
    --entry
    "rust-${NEXT_RUST_VERSION}-x86_64-unknown-linux-gnu.tar.xz"
    "https://static.rust-lang.org/dist/${NEXT_RUST_DATE}/rust-${NEXT_RUST_VERSION}-x86_64-unknown-linux-gnu.tar.xz"
    "$SIZE_NEXT_RUST_LINUX"
    "$SHA256_NEXT_RUST_LINUX"
    "static.rust-lang.org"
    --entry
    "rust-std-${NEXT_RUST_VERSION}-aarch64-apple-darwin.tar.xz"
    "https://static.rust-lang.org/dist/${NEXT_RUST_DATE}/rust-std-${NEXT_RUST_VERSION}-aarch64-apple-darwin.tar.xz"
    "$SIZE_NEXT_RUST_STD_MACOS"
    "$SHA256_NEXT_RUST_STD_MACOS"
    "static.rust-lang.org"
    --entry
    "rust-std-${NEXT_RUST_VERSION}-aarch64-apple-ios.tar.xz"
    "https://static.rust-lang.org/dist/${NEXT_RUST_DATE}/rust-std-${NEXT_RUST_VERSION}-aarch64-apple-ios.tar.xz"
    "$SIZE_NEXT_RUST_STD_IOS"
    "$SHA256_NEXT_RUST_STD_IOS"
    "static.rust-lang.org"
    --entry
    "rust-std-${NEXT_RUST_VERSION}-aarch64-linux-android.tar.xz"
    "https://static.rust-lang.org/dist/${NEXT_RUST_DATE}/rust-std-${NEXT_RUST_VERSION}-aarch64-linux-android.tar.xz"
    "$SIZE_NEXT_RUST_STD_ANDROID"
    "$SHA256_NEXT_RUST_STD_ANDROID"
    "static.rust-lang.org"
    --entry
    "rust-std-${NEXT_RUST_VERSION}-x86_64-linux-android.tar.xz"
    "https://static.rust-lang.org/dist/${NEXT_RUST_DATE}/rust-std-${NEXT_RUST_VERSION}-x86_64-linux-android.tar.xz"
    "$SIZE_NEXT_RUST_STD_ANDROID_X86_64"
    "$SHA256_NEXT_RUST_STD_ANDROID_X86_64"
    "static.rust-lang.org"
    --entry
    "rust-std-${NEXT_RUST_VERSION}-x86_64-pc-windows-msvc.tar.xz"
    "https://static.rust-lang.org/dist/${NEXT_RUST_DATE}/rust-std-${NEXT_RUST_VERSION}-x86_64-pc-windows-msvc.tar.xz"
    "$SIZE_NEXT_RUST_STD_WINDOWS"
    "$SHA256_NEXT_RUST_STD_WINDOWS"
    "static.rust-lang.org"
)
readonly -a WINDOWS_EVALUATION_ARGS=(
    --entry
    "win11.iso"
    "https://software-static.download.prss.microsoft.com/dbazure/${WIN11_ISO_NAME}"
    "$SIZE_WIN11_ISO"
    "$SHA256_WIN11_ISO"
    "software-static.download.prss.microsoft.com"
)
# windows-vs-layout.py makes this archive from the files that windows-vs-layout.tsv lists. The URL
# only records where that list came from.
readonly -a WINDOWS_VS_LAYOUT_ARGS=(
    --entry
    "vs-buildtools.layout.tar"
    "$VS_BUILDTOOLS_CATALOG_URL"
    "$SIZE_VS_BUILDTOOLS"
    "$SHA256_VS_BUILDTOOLS"
    "download.visualstudio.microsoft.com"
)
declare -a VCPKG_FIXED_ARCHIVE_ARGS=()
declare -a FLUTTER_PEER_FIXED_ARCHIVE_ARGS=()
readonly SYSTEMD_SMOKE_IMAGE_NAME="debian-12-genericcloud-amd64-${DEBIAN_SYSTEMD_SMOKE_IMAGE_BUILD}.qcow2"
readonly -a SYSTEMD_SMOKE_IMAGE_ARGS=(
    --entry
    "$SYSTEMD_SMOKE_IMAGE_NAME"
    "https://cloud.debian.org/images/cloud/bookworm/${DEBIAN_SYSTEMD_SMOKE_IMAGE_BUILD}/$SYSTEMD_SMOKE_IMAGE_NAME"
    "$SIZE_DEBIAN_SYSTEMD_SMOKE_IMAGE"
    "$SHA256_DEBIAN_SYSTEMD_SMOKE_IMAGE"
    "cloud.debian.org,laotzu.ftp.acc.umu.se"
)

ONLINE_FETCH_TMP="$(umask 077 && mktemp -d /tmp/rustdesk-online-fetch.XXXXXXXXXX)" \
    || die "cannot create the private online-fetch workspace"
ONLINE_FETCH_TMP_ID="$(stat -c '%d:%i' -- "$ONLINE_FETCH_TMP")"
readonly ONLINE_FETCH_TMP ONLINE_FETCH_TMP_ID
cleanup_online_fetch_tmp() {
    local status=$? cleanup_failed=0
    trap - EXIT
    trap '' HUP INT TERM
    if [ -n "$ONLINE_FETCH_TMP" ]; then
        if [ ! -d "$ONLINE_FETCH_TMP" ] || [ -L "$ONLINE_FETCH_TMP" ] \
           || [ "$(stat -c '%d:%i' -- "$ONLINE_FETCH_TMP" 2>/dev/null)" != "$ONLINE_FETCH_TMP_ID" ]; then
            echo "[FATAL] online-fetch private workspace identity changed: $ONLINE_FETCH_TMP" >&2
            cleanup_failed=1
        elif ! /usr/bin/python3 "$LIB_DIR/verify-private-tree-closure.py" \
            --remove-private-root "$ONLINE_FETCH_TMP" --expected-identity "$ONLINE_FETCH_TMP_ID"; then
            echo "[FATAL] online-fetch private workspace cleanup failed: $ONLINE_FETCH_TMP" >&2
            cleanup_failed=1
        elif [ -e "$ONLINE_FETCH_TMP" ] || [ -L "$ONLINE_FETCH_TMP" ]; then
            echo "[FATAL] online-fetch private workspace remains after cleanup: $ONLINE_FETCH_TMP" >&2
            cleanup_failed=1
        fi
    fi
    [ "$cleanup_failed" -eq 0 ] || [ "$status" -ne 0 ] || status=1
    exit "$status"
}
trap cleanup_online_fetch_tmp EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

readonly ONLINE_FETCH_DOCKER_CONFIG="$ONLINE_FETCH_TMP/docker-config"
readonly ONLINE_FETCH_BUILDX_DIR="$ONLINE_FETCH_DOCKER_CONFIG/cli-plugins"
readonly ONLINE_FETCH_BUILDX_PLUGIN="$ONLINE_FETCH_BUILDX_DIR/docker-buildx"
install -d -m 0700 "$ONLINE_FETCH_DOCKER_CONFIG" "$ONLINE_FETCH_BUILDX_DIR"
install -m 0500 "$BUILDX_SOURCE" "$ONLINE_FETCH_BUILDX_PLUGIN"
printf '{}\n' >"$ONLINE_FETCH_DOCKER_CONFIG/config.json"
chmod 0600 "$ONLINE_FETCH_DOCKER_CONFIG/config.json"
export DOCKER_HOST="$ONLINE_FETCH_DOCKER_HOST"
export DOCKER_CONFIG="$ONLINE_FETCH_DOCKER_CONFIG"

# This Docker belongs to the VM of this one run.
online_docker() {
    env -i PATH=/usr/bin:/bin HOME="$ONLINE_FETCH_TMP" DOCKER_HOST="$ONLINE_FETCH_DOCKER_HOST" \
        DOCKER_CONFIG="$ONLINE_FETCH_DOCKER_CONFIG" BUILDX_GIT_INFO=false "$DOCKER_BIN" "$@"
}

online_buildx_build() {
    online_docker buildx --builder "$ONLINE_FETCH_BUILDX_BUILDER" build "$@"
}

online_docker buildx create --name "$ONLINE_FETCH_BUILDX_BUILDER" --driver remote "$ONLINE_FETCH_BUILDKIT_ENDPOINT" >/dev/null \
    && online_docker buildx --builder "$ONLINE_FETCH_BUILDX_BUILDER" inspect --bootstrap >/dev/null \
    || die "BuildKit does not answer"
if [ "$ONLINE_FETCH_VM_AUTHORITY_PROBE" -eq 1 ]; then
    exit 0
fi

online_source_git() {
    /usr/bin/env -i \
        PATH=/usr/bin:/bin \
        HOME="$ONLINE_FETCH_TMP" \
        GIT_CONFIG_NOSYSTEM=1 \
        GIT_CONFIG_GLOBAL=/dev/null \
        GIT_ATTR_NOSYSTEM=1 \
        GIT_EXEC_PATH="$GIT_EXEC_PATH" \
        GIT_TEMPLATE_DIR="$GIT_TEMPLATE_DIR" \
        GIT_ALLOW_PROTOCOL=file \
        GIT_NO_REPLACE_OBJECTS=1 \
        GIT_OPTIONAL_LOCKS=0 \
        "$GIT_BIN" \
        -c core.hooksPath=/dev/null \
        -c core.attributesFile=/dev/null \
        -c core.fsmonitor=false \
        -C "$REPO_ROOT" \
        "$@"
}

verify_gradle_live_checkout_state() {
    local phase="$1" dirt index_flags sparse sparse_status=0 status=0
    if sparse="$(online_source_git config --local --no-includes --bool core.sparseCheckout)"; then
        if [ "$sparse" = true ]; then
            echo "[FATAL] $phase: sparse checkout is forbidden" >&2
            status=1
        fi
    else
        sparse_status=$?
        if [ "$sparse_status" -ne 1 ]; then
            echo "[FATAL] $phase: cannot inspect sparse-checkout state" >&2
            status=1
        fi
    fi
    if index_flags="$(online_source_git ls-files -v)"; then
        if printf '%s\n' "$index_flags" \
            | /usr/bin/awk 'substr($0,1,1) != "H" { found=1 } END { exit found ? 0 : 1 }'
        then
            echo "[FATAL] $phase: assume-unchanged, skip-worktree, or noncanonical index flags are forbidden" >&2
            status=1
        fi
    else
        echo "[FATAL] $phase: cannot inspect tracked-file index flags" >&2
        status=1
    fi
    if ! online_source_git diff --no-ext-diff --quiet --ignore-submodules=none --; then
        echo "[FATAL] $phase: tracked worktree bytes differ from the index" >&2
        status=1
    fi
    if ! online_source_git diff --cached --no-ext-diff --quiet --ignore-submodules=none --; then
        echo "[FATAL] $phase: index differs from HEAD" >&2
        status=1
    fi
    if dirt="$(online_source_git status --porcelain=v1 --untracked-files=all)"; then
        if [ -n "$dirt" ]; then
            echo "[FATAL] $phase: source tree is not clean, including untracked files:
$dirt" >&2
            status=1
        fi
    else
        echo "[FATAL] $phase: cannot inspect source-tree status" >&2
        status=1
    fi
    return "$status"
}

verify_clean_live_checkout_state() {
    local phase="$1" attributes grafts replacements status=0
    verify_gradle_live_checkout_state "$phase" || status=$?
    if attributes="$(online_source_git rev-parse --git-path info/attributes)"; then
        case "$attributes" in
            /*) ;;
            *) attributes="$REPO_ROOT/$attributes" ;;
        esac
        if [ -e "$attributes" ] || [ -L "$attributes" ]; then
            echo "[FATAL] $phase: repository-local Git attributes are forbidden" >&2
            status=1
        fi
    else
        echo "[FATAL] $phase: cannot resolve repository-local Git attributes" >&2
        status=1
    fi
    if grafts="$(online_source_git rev-parse --git-path info/grafts)"; then
        case "$grafts" in
            /*) ;;
            *) grafts="$REPO_ROOT/$grafts" ;;
        esac
        if [ -e "$grafts" ] || [ -L "$grafts" ]; then
            echo "[FATAL] $phase: Git graft state is forbidden" >&2
            status=1
        fi
    else
        echo "[FATAL] $phase: cannot resolve Git graft authority" >&2
        status=1
    fi
    if replacements="$(
        online_source_git for-each-ref --format='%(refname)' refs/replace
    )"; then
        if [ -n "$replacements" ]; then
            echo "[FATAL] $phase: Git replacement refs are forbidden" >&2
            status=1
        fi
    else
        echo "[FATAL] $phase: cannot inspect Git replacement refs" >&2
        status=1
    fi
    return "$status"
}

# Online acquisition intentionally retains outbound bridge networking. It never
# publishes a port or joins a host namespace. Every producer otherwise receives
# the same immutable, numeric-nonroot, capability-free, resource-bounded floor.
online_docker_run() {
    online_docker run --rm --pull=never --network=bridge --read-only \
        --user "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID" \
        --cap-drop=ALL --security-opt=no-new-privileges \
        --pids-limit=2048 --memory=16g --memory-swap=16g --cpus=4 \
        --tmpfs /tmp:rw,exec,nosuid,nodev,mode=1777,size=12g \
        "$@"
}

# Host-side archive expansion is not an acquisition-network consumer. Keep its
# otherwise identical immutable non-root authority on an explicitly networkless
# profile with non-executable bounded scratch.
online_docker_run_offline() {
    online_docker run --rm --pull=never --network=none --read-only \
        --user "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID" \
        --cap-drop=ALL --security-opt=no-new-privileges \
        --pids-limit=512 --memory=4g --memory-swap=4g --cpus=2 \
        --tmpfs /tmp:rw,noexec,nosuid,nodev,mode=1777,size=256m \
        "$@"
}

# Offline Cargo resolution installs the pinned Rust toolchain in scratch before it
# parses the complete 2.3 GiB vendor closure. Give that semantic check executable,
# bounded scratch without granting it acquisition networking or any writable input.
online_docker_run_cargo_semantic() {
    online_docker run --rm --pull=never --network=none --read-only \
        --user "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID" \
        --cap-drop=ALL --security-opt=no-new-privileges \
        --pids-limit=256 --memory=4g --memory-swap=4g --cpus=2 \
        --tmpfs /tmp:rw,exec,nosuid,nodev,mode=1777,size=4g \
        "$@"
}

# Pub resolution needs the pinned Flutter SDK and a complete cache in executable
# scratch. Both the networked cache producer and the archive projection replay use
# this one networkless, non-root, capability-free semantic authority.
online_docker_run_pub_semantic() {
    online_docker run --rm --pull=never --network=none --read-only \
        --user "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID" \
        --cap-drop=ALL --security-opt=no-new-privileges \
        --pids-limit=512 --memory=8g --memory-swap=8g --cpus=4 \
        --tmpfs /tmp:rw,exec,nosuid,nodev,mode=1777,size=5g \
        "$@"
}

# Exact archive acquisition needs outbound HTTPS but no compiler-sized scratch,
# executable temporary storage, or broad cache/source authority.
online_docker_run_archive_acquisition() {
    online_docker run --rm --pull=never --network=bridge --read-only \
        --user "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID" \
        --cap-drop=ALL --security-opt=no-new-privileges \
        --pids-limit=256 --memory=4g --memory-swap=4g --cpus=2 \
        --tmpfs /tmp:rw,noexec,nosuid,nodev,mode=1777,size=256m \
        "$@"
}

# Large-archive discovery verifies official publisher inputs in private
# scratch, one at a time.  It retains the narrow acquisition profile: outbound
# guest bridge only, no published ports, immutable non-root authority, and
# non-executable temporary storage.  It cannot write canonical inputs.
online_docker_run_large_archive_discovery() {
    online_docker run --rm --pull=never --network=bridge --read-only \
        --user "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID" \
        --cap-drop=ALL --security-opt=no-new-privileges \
        --pids-limit=256 --memory=8g --memory-swap=8g --cpus=4 \
        --tmpfs /tmp:rw,noexec,nosuid,nodev,mode=1777,size=6g \
        "$@"
}

prepare_online_root() {
    if [ -e "$ONLINE_STATE_ROOT" ] || [ -L "$ONLINE_STATE_ROOT" ]; then
        [ -d "$ONLINE_STATE_ROOT" ] && [ ! -L "$ONLINE_STATE_ROOT" ] \
            || die "online cache state root is not one real directory"
        [ "$(/usr/bin/stat -c '%u:%g' -- "$ONLINE_STATE_ROOT")" = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID" ] \
            || die "online cache state root is not owned by the acquisition identity"
        /usr/bin/chmod 0700 "$ONLINE_STATE_ROOT"
    else
        /usr/bin/install -d -m 0700 "$ONLINE_STATE_ROOT"
    fi
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_STATE_ROOT")" = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
        || die "online cache state root is not current-user-private mode 0700"
    if [ -e "$ONLINE_DIR" ] || [ -L "$ONLINE_DIR" ]; then
        [ -d "$ONLINE_DIR" ] && [ ! -L "$ONLINE_DIR" ] \
            || die "online cache root is not one real directory"
        [ "$(/usr/bin/stat -c '%u:%g' -- "$ONLINE_DIR")" = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID" ] \
            || die "online cache root is not owned by the acquisition identity"
        /usr/bin/chmod 0700 "$ONLINE_DIR"
    else
        /usr/bin/install -d -m 0700 "$ONLINE_DIR"
    fi
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_DIR")" = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
        || die "online cache root is not current-user-private mode 0700"
}

prepare_retired_online_input_root() {
    [ -d "$ONLINE_STATE_ROOT" ] && [ ! -L "$ONLINE_STATE_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$ONLINE_STATE_ROOT")" \
             = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
        || die "online cache state root is not acquisition-identity-owned mode 0700"
    if [ -e "$RETIRED_ONLINE_INPUT_ROOT" ] || [ -L "$RETIRED_ONLINE_INPUT_ROOT" ]; then
        [ -d "$RETIRED_ONLINE_INPUT_ROOT" ] && [ ! -L "$RETIRED_ONLINE_INPUT_ROOT" ] \
            || die "retired online-input root is not one real directory"
    else
        /usr/bin/install -d -m 0700 -- "$RETIRED_ONLINE_INPUT_ROOT"
    fi
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$RETIRED_ONLINE_INPUT_ROOT")" \
       = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
        || die "retired online-input root is not acquisition-identity-owned mode 0700"
    [ "$(/usr/bin/stat -c '%d' -- "$RETIRED_ONLINE_INPUT_ROOT")" \
       = "$(/usr/bin/stat -c '%d' -- "$ONLINE_DIR")" ] \
        || die "retired online-input root is not on the online filesystem"
}

retire_archived_online_input() {
    [ "$#" -eq 2 ] || die "retired online-input cleanup requires PATH and LABEL"
    local archive="$1" label="$2" archive_parent archive_id
    archive_parent="$(/usr/bin/dirname -- "$archive")" \
        || die "cannot derive $label archive parent"
    [ "$archive_parent" = "$RETIRED_ONLINE_INPUT_ROOT" ] \
        || die "$label archive is outside the retired online-input root"
    [ -d "$archive" ] && [ ! -L "$archive" ] \
        || die "$label archive is not one real directory"
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$archive")" \
       = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
        || die "$label archive is not acquisition-identity-owned mode 0700"
    archive_id="$(/usr/bin/stat -c '%d:%i' -- "$archive")" \
        || die "cannot record $label archive identity"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/restore-private-directory-modes.py" \
        --root "$archive" --expected-identity "$archive_id" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore $label archive traversal before retirement"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/verify-private-tree-closure.py" \
        --remove-private-root "$archive" --expected-identity "$archive_id" \
        || die "cannot retire the exact $label archive"
    [ ! -e "$archive" ] && [ ! -L "$archive" ] \
        || die "$label archive survived exact retirement"
}

retire_empty_online_input_root() {
    [ "$#" -eq 0 ] || die "retired online-input root cleanup takes no arguments"
    [ -d "$RETIRED_ONLINE_INPUT_ROOT" ] && [ ! -L "$RETIRED_ONLINE_INPUT_ROOT" ] \
        || die "retired online-input root is not one real directory before cleanup"
    local retired_root_id
    retired_root_id="$(/usr/bin/stat -c '%d:%i' -- "$RETIRED_ONLINE_INPUT_ROOT")" \
        || die "cannot record retired online-input root identity"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/verify-private-tree-closure.py" \
        --remove-empty-private-root "$RETIRED_ONLINE_INPUT_ROOT" \
        --expected-identity "$retired_root_id" \
        || die "cannot retire the empty online-input record root"
    [ ! -e "$RETIRED_ONLINE_INPUT_ROOT" ] && [ ! -L "$RETIRED_ONLINE_INPUT_ROOT" ] \
        || die "empty retired online-input root survived cleanup"
}

retire_empty_online_input_root_if_present() {
    [ "$#" -eq 0 ] || die "conditional retired online-input root cleanup takes no arguments"
    if [ ! -e "$RETIRED_ONLINE_INPUT_ROOT" ] && [ ! -L "$RETIRED_ONLINE_INPUT_ROOT" ]; then
        return 0
    fi
    prepare_retired_online_input_root
    retire_empty_online_input_root
}

reconcile_retired_online_input_archives() {
    [ "$#" -eq 0 ] || die "retired online-input reconciliation takes no arguments"
    if [ ! -e "$RETIRED_ONLINE_INPUT_ROOT" ] && [ ! -L "$RETIRED_ONLINE_INPUT_ROOT" ]; then
        return 0
    fi
    prepare_retired_online_input_root
    local archives=() archive archive_name
    mapfile -d '' archives < <(
        /usr/bin/find "$RETIRED_ONLINE_INPUT_ROOT" -mindepth 1 -maxdepth 1 -print0
    ) || die "cannot enumerate retired online-input archives"
    for archive in "${archives[@]}"; do
        archive_name="${archive##*/}"
        [[ "$archive_name" =~ ^(pub-cache|gradle-home)-[0-9a-f]+-[0-9a-f]+-[0-9a-f]+-[0-9a-f]+$ ]] \
            || die "retired online-input root contains an unknown entry: $archive_name"
        retire_archived_online_input "$archive" "interrupted completed replacement"
        log "Interrupted completed online-input replacement archive was exactly retired: $archive_name"
    done
    retire_empty_online_input_root
}

# The installed-systemd behavior gate needs a real PID-1/cgroup environment but
# must never borrow the host manager or host cgroup tree. Keep its immutable,
# publisher-hashed Debian base in the private harness state used for VM images.
# This explicit mode remains the sole network acquisition path; the smoke itself
# runs QEMU with `-nic none` and a throwaway CoW overlay.
fetch_debian_systemd_smoke_image() {
    local harness_state="$REPO_ROOT/.harness-state"
    local state_dir="$harness_state/debian-systemd-smoke"
    local dest="$state_dir/$SYSTEMD_SMOKE_IMAGE_NAME"
    local metadata
    if [ -e "$harness_state" ] || [ -L "$harness_state" ]; then
        [ -d "$harness_state" ] && [ ! -L "$harness_state" ] \
            || die "harness state root is not one real directory"
    else
        /usr/bin/install -d -m 0700 -- "$harness_state"
    fi
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$harness_state")" \
       = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
        || die "harness state root is not acquisition-identity-owned mode 0700"
    if [ -e "$state_dir" ] || [ -L "$state_dir" ]; then
        [ -d "$state_dir" ] && [ ! -L "$state_dir" ] \
            || die "systemd smoke state directory is not one real directory"
    else
        /usr/bin/install -d -m 0700 -- "$state_dir"
    fi
    [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$state_dir")" \
       = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
        || die "systemd smoke state directory is not acquisition-identity-owned mode 0700"
    stage_archive_bundle systemd "$state_dir" .rustdesk-debian-systemd-image \
        "pinned Debian systemd smoke image"
    verify_sha512 "$dest" "$SHA512_DEBIAN_SYSTEMD_SMOKE_IMAGE"
    metadata="$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$dest")"
    case "$metadata" in
        "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:400:1" | \
        "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:444:1") ;;
        *) die "systemd smoke image is outside its closed read-only metadata profiles" ;;
    esac
    log "Debian systemd smoke image acquired transactionally and SHA512-verified: $dest"
}

require_vcpkg_port_archives() {
    local dir="$ONLINE_DIR/vcpkg-distfiles" name expected
    while read -r name expected; do
        [ -f "$dir/$name" ] && [ ! -L "$dir/$name" ] \
            || die "native port source capture is missing: $name; run --vcpkg-distfiles first"
        [ "$(sha512sum "$dir/$name" | awk '{print $1}')" = "$expected" ] \
            || die "native port source capture SHA512 mismatch: $name"
    done <<EOF
libsodium-${LIBSODIUM_VERSION}.tar.gz $SHA512_LIBSODIUM_SOURCE
libvpx-${LIBVPX_SOURCE_REF}.tar.gz $SHA512_LIBVPX_SOURCE
opus-v${OPUS_VERSION}.tar.gz $SHA512_OPUS_SOURCE
EOF
}

# ── Rust crate world: vendor the committed lockfile (incl. git-sourced records) ──
# Cargo receives one exact committed source snapshot, one pinned Rust archive, and
# two private outputs. The live checkout, broad online cache, and final names are
# never producer mounts. A separate networkless Cargo process must resolve the
# lockfile from the sealed candidate before the host authorizes publication.
cargo_vendor_output_tool() {
    [ -n "${GRADLE_SOURCE_AUTHORITY:-}" ] \
        || die "Cargo vendor output authority requires the exact source snapshot"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/online-cargo-vendor-output.py" "$@"
}

cargo_vendor_output_args() {
    printf '%s\0' \
        --source-commit "$GRADLE_SOURCE_COMMIT" \
        --source-tree "$GRADLE_SOURCE_TREE" \
        --source-archive-sha256 "$GRADLE_SOURCE_ARCHIVE_SHA256" \
        --builder "$DEB_BUILDER_CONFIG_ID" \
        --rust-sha256 "$SHA256_RUST_1_75" \
        --vendor-sha256 "$SHA256_CARGO_VENDOR_CLOSURE_V1" \
        --config-sha256 "$SHA256_CARGO_VENDOR_CONFIG" \
        --config-vendor-path "/online/cargo-vendor" \
        --config-size "$SIZE_CARGO_VENDOR_CONFIG" \
        --files "$CARGO_VENDOR_FILES_V1" \
        --directories "$CARGO_VENDOR_DIRECTORIES_V1" \
        --content-bytes "$CARGO_VENDOR_CONTENT_BYTES_V1"
}

maintenance_print_cargo_vendor_candidate() {
    local candidate staging raw raw_before raw_after config_sha256 config_size
    local restore_nullglob=0
    local -a candidates=()
    if ! shopt -q nullglob; then
        shopt -s nullglob
        restore_nullglob=1
    fi
    candidates=("$ONLINE_DIR"/.rustdesk-cargo-vendor.*.tree)
    [ "$restore_nullglob" -eq 0 ] || shopt -u nullglob
    [ "${#candidates[@]}" -eq 1 ] \
        || die "maintenance Cargo vendor inspection requires exactly one retained candidate"
    candidate=${candidates[0]}
    [[ "${candidate##*/}" =~ ^\.rustdesk-cargo-vendor\.[A-Za-z0-9_]{8,64}\.tree$ ]] \
        || die "retained Cargo vendor candidate name is malformed"
    [ -d "$candidate" ] && [ ! -L "$candidate" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$candidate")" = \
             "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
        || die "retained Cargo vendor candidate metadata differs"
    staging=${candidate%.tree}
    raw=$staging/raw-config.toml
    [ -d "$staging" ] && [ ! -L "$staging" ] \
        && [ -f "$raw" ] && [ ! -L "$raw" ] \
        && [ "$(/usr/bin/stat -c '%u:%g:%a:%h' -- "$raw")" = \
             "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:600:1" ] \
        || die "retained Cargo vendor transaction metadata differs"
    raw_before="$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$raw"):$(/usr/bin/sha256sum "$raw")"
    config_sha256="$(
        /usr/bin/sed 's#^directory = "/outputs/vendor"$#directory = "/online/cargo-vendor"#' "$raw" \
            | /usr/bin/sha256sum | /usr/bin/awk '{ print $1 }'
    )"
    config_size="$(
        /usr/bin/sed 's#^directory = "/outputs/vendor"$#directory = "/online/cargo-vendor"#' "$raw" \
            | /usr/bin/wc -c
    )"
    raw_after="$(/usr/bin/stat -c '%d:%i:%u:%g:%a:%h:%s' -- "$raw"):$(/usr/bin/sha256sum "$raw")"
    [ "$raw_after" = "$raw_before" ] \
        || die "retained Cargo vendor raw config changed during inspection"
    printf 'cargo_vendor_config_sha256=%s\ncargo_vendor_config_size=%s\n' \
        "$config_sha256" "$config_size"
    /usr/bin/python3 -I -S "$LIB_DIR/online-input-provenance.py" \
        maintenance-print-root --tree "$candidate"
}

retire_cargo_vendor_output_staging() {
    local staging="$1" staging_id="$2" disposition candidate candidate_id
    local output_args=()
    mapfile -d '' output_args < <(cargo_vendor_output_args)
    disposition="$(
        cargo_vendor_output_tool recover \
            --online "$ONLINE_DIR" --staging "$staging" \
            --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
            "${output_args[@]}"
    )" || die "cannot reconcile private Cargo vendor staging"
    log "Cargo vendor staging reconciliation: $disposition"
    candidate="${staging}.tree"
    if [ -e "$candidate" ] || [ -L "$candidate" ]; then
        [ -d "$candidate" ] && [ ! -L "$candidate" ] \
            || die "reserved Cargo vendor tree is not one real directory: $candidate"
        candidate_id="$(/usr/bin/stat -c '%d:%i' -- "$candidate")"
        /usr/bin/python3 -I -S \
            "$GRADLE_SOURCE_AUTHORITY/scripts/restore-private-directory-modes.py" \
            --root "$candidate" --expected-identity "$candidate_id" \
            --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
            || die "cannot restore private Cargo vendor candidate traversal"
        /usr/bin/python3 -I -S \
            "$GRADLE_SOURCE_AUTHORITY/scripts/verify-private-tree-closure.py" \
            --remove-private-root "$candidate" --expected-identity "$candidate_id" \
            || die "cannot retire private Cargo vendor candidate"
    fi
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/restore-private-directory-modes.py" \
        --root "$staging" --expected-identity "$staging_id" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private Cargo vendor transaction traversal"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/verify-private-tree-closure.py" \
        --remove-private-root "$staging" --expected-identity "$staging_id" \
        || die "cannot retire private Cargo vendor transaction"
    [ ! -e "$staging" ] && [ ! -L "$staging" ] \
        && [ ! -e "$candidate" ] && [ ! -L "$candidate" ] \
        || die "private Cargo vendor transaction survived retirement"
}

recover_cargo_vendor_output_staging() {
    local reserved=() staging staging_id base
    mapfile -d '' reserved < <(
        /usr/bin/find "$ONLINE_DIR" -mindepth 1 -maxdepth 1 \
            -name ".rustdesk-cargo-vendor.*" -print0
    )
    for staging in "${reserved[@]}"; do
        case "$staging" in
            *.tree)
                [[ "${staging##*/}" =~ ^\.rustdesk-cargo-vendor\.[A-Za-z0-9_]{8,64}\.tree$ ]] \
                    || die "reserved Cargo vendor candidate name is malformed: $staging"
                base="${staging%.tree}"
                [ -d "$base" ] && [ ! -L "$base" ] \
                    || die "orphaned Cargo vendor candidate has no transaction: $staging"
                ;;
            *)
                [[ "${staging##*/}" =~ ^\.rustdesk-cargo-vendor\.[A-Za-z0-9_]{8,64}$ ]] \
                    || die "reserved Cargo vendor transaction name is malformed: $staging"
                [ -d "$staging" ] && [ ! -L "$staging" ] \
                    || die "reserved Cargo vendor transaction is not one real directory: $staging"
                ;;
        esac
    done
    for staging in "${reserved[@]}"; do
        case "$staging" in
            *.tree) continue ;;
        esac
        staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
        retire_cargo_vendor_output_staging "$staging" "$staging_id"
    done
}

verify_cargo_vendor_source_unchanged() {
    (
        prepare_gradle_source
        retire_gradle_source_build
    )
}

vendor_cargo() {
    local builder="$DEB_BUILDER_CONFIG_ID"
    local producer_status=0 source_status=0 input_status=0
    local output_status=0 semantic_status=0 publication_status=0
    local lock_fd staging staging_id candidate work
    local output_args=()
    load_image deb-builder
    [ -f "$CARGO_VENDOR_OUTPUT_HELPER" ] && [ ! -L "$CARGO_VENDOR_OUTPUT_HELPER" ] \
        || die "Cargo vendor output helper is not one real source file"
    verify_sha256 \
        "$ONLINE_DIR/rust-${RUST_VERSION}.tar.xz" "$SHA256_RUST_1_75"
    prepare_gradle_source
    retire_gradle_source_build
    mapfile -d '' output_args < <(cargo_vendor_output_args)
    exec {lock_fd}<"$ONLINE_DIR" \
        || die "cannot open the online root for Cargo vendor serialization"
    "$FLOCK_BIN" --exclusive --nonblock "$lock_fd" \
        || die "another Cargo vendor transaction already owns the online root"
    recover_cargo_vendor_output_staging
    if [ ! -e "$ONLINE_DIR/cargo-vendor" ] && [ -e "$ONLINE_DIR/previous-cargo-vendor" ]; then
        die "previous-cargo-vendor in $ONLINE_DIR is the only copy; rename it to cargo-vendor, and previous-cargo-vendor-config.toml to cargo-vendor-config.toml if that is missing"
    fi
    if [ -e "$ONLINE_DIR/cargo-vendor" ] || [ -L "$ONLINE_DIR/cargo-vendor" ] \
       || [ -e "$ONLINE_DIR/cargo-vendor-config.toml" ] \
       || [ -L "$ONLINE_DIR/cargo-vendor-config.toml" ]
    then
        if cargo_vendor_output_tool check-complete \
            --online "$ONLINE_DIR" \
            --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
            "${output_args[@]}"
        then
            "$FLOCK_BIN" --unlock "$lock_fd" \
                || die "cannot release the Cargo vendor transaction lock"
            exec {lock_fd}<&-
            log "Cargo vendor closure and source map already exact, skipping"
            return 0
        fi
        [ ! -e "$ONLINE_DIR/previous-cargo-vendor" ] \
            && [ ! -e "$ONLINE_DIR/previous-cargo-vendor-config.toml" ] \
            || die "delete the previous-cargo-vendor* in $ONLINE_DIR first; cargo-vendor is in place"
        log "the present Cargo vendor closure has other pins; it is set aside when the new one is complete"
    fi
    staging="$(
        umask 077
        /usr/bin/mktemp -d "$ONLINE_DIR/.rustdesk-cargo-vendor.XXXXXXXXXX"
    )" || die "cannot create same-filesystem private Cargo vendor staging"
    staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
    if ! cargo_vendor_output_tool prepare \
        --online "$ONLINE_DIR" --staging "$staging" \
        --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
        "${output_args[@]}"
    then
        retire_cargo_vendor_output_staging "$staging" "$staging_id"
        die "cannot prepare private Cargo vendor staging"
    fi
    candidate="${staging}.tree"
    # On the guest's disk: Cargo's downloads, unpacked, would fill the memory of a small VM.
    work="$ONLINE_FETCH_TMP/cargo-vendor"
    /usr/bin/install -d -m 0700 "$work"
    log "vendoring the exact committed lockfile into one private checked output"
    online_docker_run \
        --env "RUSTDESK_RUST_VERSION=$RUST_VERSION" \
        --mount "type=bind,source=$GRADLE_SOURCE_AUTHORITY,target=/source,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$ONLINE_DIR/rust-${RUST_VERSION}.tar.xz,target=/inputs/rust.tar.xz,readonly" \
        --mount "type=bind,source=$candidate,target=/outputs/vendor" \
        --mount "type=bind,source=$staging/raw-config.toml,target=/outputs/raw-config.toml" \
        --mount "type=bind,source=$work,target=/work,bind-recursive=disabled" \
        --workdir /source \
        "$(online_fetch_builder_runtime_ref "$builder")" /bin/bash --noprofile --norc -euo pipefail -c '
            umask 077
            mkdir /work/rust /work/home /work/cargo-home /work/cargo-target
            toolchain="rust-${RUSTDESK_RUST_VERSION}.0-x86_64-unknown-linux-gnu"
            tar -C /work/rust -xf /inputs/rust.tar.xz --no-same-owner --strip-components=2 --exclude=manifest.in \
                "$toolchain"/{rustc,cargo,rust-std-x86_64-unknown-linux-gnu}
            export HOME=/work/home
            export CARGO_HOME=/work/cargo-home
            export CARGO_TARGET_DIR=/work/cargo-target
            export CARGO_NET_GIT_FETCH_WITH_CLI=false
            export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
            export GIT_ATTR_NOSYSTEM=1 GIT_OPTIONAL_LOCKS=0
            export PATH=/work/rust/bin:/usr/bin:/bin
            cargo vendor --locked --versioned-dirs \
                --manifest-path /source/Cargo.toml \
                --sync /source/scripts/camera-native-probe/Cargo.toml /outputs/vendor \
                > /outputs/raw-config.toml
            rm -rf /work/rust /work/home /work/cargo-home /work/cargo-target
        ' || producer_status=$?
    verify_sha256 \
        "$ONLINE_DIR/rust-${RUST_VERSION}.tar.xz" "$SHA256_RUST_1_75" \
        || input_status=$?
    verify_cargo_vendor_source_unchanged || source_status=$?
    cargo_vendor_output_tool verify \
        --online "$ONLINE_DIR" --staging "$staging" \
        --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
        "${output_args[@]}" \
        || output_status=$?
    if [ "$producer_status" -eq 0 ] && [ "$source_status" -eq 0 ] \
       && [ "$input_status" -eq 0 ] && [ "$output_status" -eq 0 ]
    then
        online_docker_run_cargo_semantic \
            --env "RUSTDESK_RUST_VERSION=$RUST_VERSION" \
            --mount "type=bind,source=$GRADLE_SOURCE_AUTHORITY,target=/source,readonly,bind-recursive=disabled" \
            --mount "type=bind,source=$ONLINE_DIR/rust-${RUST_VERSION}.tar.xz,target=/inputs/rust.tar.xz,readonly" \
            --mount "type=bind,source=$candidate,target=/vendor,readonly,bind-recursive=disabled" \
            --mount "type=bind,source=$staging/cargo-vendor-config.toml,target=/inputs/config.toml,readonly" \
            --workdir /source \
            "$(online_fetch_builder_runtime_ref "$builder")" /bin/bash --noprofile --norc -euo pipefail -c '
                umask 077
                mkdir /tmp/rust /tmp/home /tmp/cargo-home /tmp/cargo-target
                toolchain="rust-${RUSTDESK_RUST_VERSION}.0-x86_64-unknown-linux-gnu"
                tar -C /tmp/rust -xf /inputs/rust.tar.xz --no-same-owner --strip-components=2 --exclude=manifest.in \
                    "$toolchain"/{rustc,cargo,rust-std-x86_64-unknown-linux-gnu}
                /usr/bin/python3 -I -S -c "import sys; from pathlib import Path; source = Path(\"/inputs/config.toml\").read_bytes(); lines = source.splitlines(keepends=True); matches = [index for index, line in enumerate(lines) if line.startswith(b\"directory = \")]; len(matches) == 1 or sys.exit(\"Cargo vendor directory authority is ambiguous\"); lines[matches[0]] = b\"directory = \\\"/vendor\\\"\\n\"; Path(\"/tmp/cargo-home/config.toml\").write_bytes(b\"\".join(lines))"
                chmod 0400 /tmp/cargo-home/config.toml
                export HOME=/tmp/home
                export CARGO_HOME=/tmp/cargo-home
                export CARGO_TARGET_DIR=/tmp/cargo-target
                export CARGO_NET_OFFLINE=true CARGO_NET_RETRY=0
                export CARGO_NET_GIT_FETCH_WITH_CLI=false
                export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
                export GIT_ATTR_NOSYSTEM=1 GIT_OPTIONAL_LOCKS=0
                export PATH=/tmp/rust/bin:/usr/bin:/bin
                cargo fetch --offline --locked --manifest-path /source/Cargo.toml
                cargo fetch --offline --locked \
                    --manifest-path /source/scripts/camera-native-probe/Cargo.toml
            ' || semantic_status=$?
    fi
    verify_sha256 \
        "$ONLINE_DIR/rust-${RUST_VERSION}.tar.xz" "$SHA256_RUST_1_75" \
        || input_status=$?
    verify_cargo_vendor_source_unchanged || source_status=$?
    if [ "$producer_status" -eq 0 ] && [ "$source_status" -eq 0 ] \
       && [ "$input_status" -eq 0 ] && [ "$output_status" -eq 0 ] \
       && [ "$semantic_status" -eq 0 ]
    then
        cargo_vendor_output_tool authorize \
            --online "$ONLINE_DIR" --staging "$staging" \
            --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
            "${output_args[@]}" \
            || output_status=$?
    fi
    if [ "$producer_status" -eq 0 ] && [ "$source_status" -eq 0 ] \
       && [ "$input_status" -eq 0 ] && [ "$output_status" -eq 0 ] \
       && [ "$semantic_status" -eq 0 ]
    then
        cargo_vendor_output_tool publish \
            --online "$ONLINE_DIR" --staging "$staging" \
            --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
            "${output_args[@]}" \
            || publication_status=$?
    fi
    retire_cargo_vendor_output_staging "$staging" "$staging_id"
    "$FLOCK_BIN" --unlock "$lock_fd" \
        || die "cannot release the Cargo vendor transaction lock"
    exec {lock_fd}<&-
    [ "$source_status" -eq 0 ] || die "Cargo vendor source authority changed"
    [ "$input_status" -eq 0 ] || die "Cargo vendor pinned input changed"
    [ "$output_status" -eq 0 ] || die "Cargo vendor output verification failed"
    [ "$producer_status" -eq 0 ] || die "Cargo vendor producer failed"
    [ "$semantic_status" -eq 0 ] || die "Cargo vendor offline resolution failed"
    [ "$publication_status" -eq 0 ] || die "Cargo vendor publication failed"
    log "Cargo vendor closure resolved, sealed, and no-clobber published"
}

# ── Fixed archive transactions ────────────────────────────────────────────────
# Remote bytes receive one private output transaction, not the online root or a
# final name. The host independently checks every exact length/digest before a
# descriptor-relative no-clobber publication. The admitted manifests are the
# fourteen toolchain/installer archives, the exact seven-archive Android build
# projection, the vcpkg/Xvfb/AT-SPI full-peer
# projection, six signed WiX packages, 35 vcpkg source/tool distfiles, the
# Windows target's standard library, the vcpkg program and the Build Tools
# layout for Windows, the Windows medium, and the one dated Debian systemd image.
load_flutter_peer_fixed_archive_manifest() {
    local name size digest url extra host manifest_sha256 count=0
    local atspi_manifest_sha256 atspi_count=0
    local -a expected_names=(libfontenc1 libxcb-xkb1 libxfont2 libxkbcommon-x11-0 libxkbfile1 x11-xkb-utils xvfb)
    local -a expected_atspi_names=(at-spi2-core gsettings-desktop-schemas)
    local -a atspi_fixed_archive_args=() xvfb_fixed_archive_args=()
    [ "${#FLUTTER_PEER_FIXED_ARCHIVE_ARGS[@]}" -eq 0 ] \
        || die "Flutter-peer fixed-archive manifest was loaded more than once"
    [ -f "$FLUTTER_PEER_PACKAGE_MANIFEST" ] \
        && [ ! -L "$FLUTTER_PEER_PACKAGE_MANIFEST" ] \
        || die "Flutter-peer package manifest is not one real file"
    manifest_sha256="$(/usr/bin/sha256sum "$FLUTTER_PEER_PACKAGE_MANIFEST" \
        | /usr/bin/awk '{print $1}')"
    while IFS=$'\t' read -r name size digest url extra || [ -n "${name:-}" ]; do
        [ -n "${name:-}" ] || continue
        [[ "$name" == \#* ]] && continue
        [ -z "${extra:-}" ] \
            || die "Flutter-peer package manifest has an extra field: $name"
        [ "$count" -lt "${#expected_names[@]}" ] \
            && [ "$name" = "${expected_names[$count]}" ] \
            || die "Flutter-peer package manifest name/order differs: $name"
        [[ "$size" =~ ^[1-9][0-9]*$ ]] \
            && [[ "$digest" =~ ^[0-9a-f]{64}$ ]] \
            || die "Flutter-peer package size or digest is malformed: $name"
        case "$url" in
            https://deb.debian.org/debian/pool/*.deb) host=deb.debian.org ;;
            https://security.debian.org/debian-security/pool/*.deb) host=security.debian.org ;;
            *) die "Flutter-peer package URL is outside the exact Debian HTTPS pools: $name" ;;
        esac
        xvfb_fixed_archive_args+=(
            --entry "xvfb-debs/$name.deb" "$url" "$size" "$digest" "$host"
        )
        count=$((count + 1))
    done <"$FLUTTER_PEER_PACKAGE_MANIFEST"
    [ "$count" -eq "${#expected_names[@]}" ] \
        || die "Flutter-peer package manifest must contain exactly seven packages"
    [ "$(/usr/bin/sha256sum "$FLUTTER_PEER_PACKAGE_MANIFEST" \
        | /usr/bin/awk '{print $1}')" = "$manifest_sha256" ] \
        || die "Flutter-peer package manifest changed while loading"
    [ -f "$FLUTTER_PEER_ATSPI_PACKAGE_MANIFEST" ] \
        && [ ! -L "$FLUTTER_PEER_ATSPI_PACKAGE_MANIFEST" ] \
        || die "Flutter-peer AT-SPI package manifest is not one real file"
    atspi_manifest_sha256="$(/usr/bin/sha256sum "$FLUTTER_PEER_ATSPI_PACKAGE_MANIFEST" \
        | /usr/bin/awk '{print $1}')"
    while IFS=$'\t' read -r name size digest url extra || [ -n "${name:-}" ]; do
        [ -n "${name:-}" ] || continue
        [[ "$name" == \#* ]] && continue
        [ -z "${extra:-}" ] \
            || die "Flutter-peer AT-SPI package manifest has an extra field: $name"
        [ "$atspi_count" -lt "${#expected_atspi_names[@]}" ] \
            && [ "$name" = "${expected_atspi_names[$atspi_count]}" ] \
            || die "Flutter-peer AT-SPI package manifest name/order differs: $name"
        [[ "$size" =~ ^[1-9][0-9]*$ ]] \
            && [[ "$digest" =~ ^[0-9a-f]{64}$ ]] \
            || die "Flutter-peer AT-SPI package size or digest is malformed: $name"
        case "$url" in
            https://deb.debian.org/debian/pool/*.deb) host=deb.debian.org ;;
            *) die "Flutter-peer AT-SPI package URL is outside the exact Debian HTTPS pool: $name" ;;
        esac
        atspi_fixed_archive_args+=(
            --entry "atspi-debs/$name.deb" "$url" "$size" "$digest" "$host"
        )
        atspi_count=$((atspi_count + 1))
    done <"$FLUTTER_PEER_ATSPI_PACKAGE_MANIFEST"
    [ "$atspi_count" -eq "${#expected_atspi_names[@]}" ] \
        || die "Flutter-peer AT-SPI manifest must contain exactly two packages"
    [ "$(/usr/bin/sha256sum "$FLUTTER_PEER_ATSPI_PACKAGE_MANIFEST" \
        | /usr/bin/awk '{print $1}')" = "$atspi_manifest_sha256" ] \
        || die "Flutter-peer AT-SPI package manifest changed while loading"
    FLUTTER_PEER_FIXED_ARCHIVE_ARGS=(
        "${atspi_fixed_archive_args[@]}"
        --entry
        "vcpkg-${VCPKG_BASELINE}.tar.gz"
        "https://github.com/microsoft/vcpkg/archive/${VCPKG_BASELINE}.tar.gz"
        "$SIZE_VCPKG_120DEAC3"
        "$SHA256_VCPKG_120DEAC3"
        "github.com,codeload.github.com,release-assets.githubusercontent.com,objects.githubusercontent.com"
        "${xvfb_fixed_archive_args[@]}"
    )
    readonly -a FLUTTER_PEER_FIXED_ARCHIVE_ARGS
}

load_vcpkg_fixed_archive_manifest() {
    local name size digest url hosts extra tool_name tool_hash tool_extra count=0
    local manifest_sha256
    declare -A acquisition_tools=()
    [ "${#VCPKG_FIXED_ARCHIVE_ARGS[@]}" -eq 0 ] \
        || die "vcpkg fixed-archive manifest was loaded more than once"
    [ -f "$VCPKG_FIXED_ARCHIVE_MANIFEST" ] && [ ! -L "$VCPKG_FIXED_ARCHIVE_MANIFEST" ] \
        || die "vcpkg fixed-archive acquisition manifest is not one real file"
    [ "$(/usr/bin/sha256sum "$REPO_ROOT/res/vcpkg/libvpx/windows-tools.sha512" \
         | /usr/bin/awk '{print $1}')" = "$SHA256_LIBVPX_WINDOWS_TOOLS_MANIFEST" ] \
        || die "libvpx Windows tool manifest differs from its pin"
    manifest_sha256="$(/usr/bin/sha256sum "$VCPKG_FIXED_ARCHIVE_MANIFEST" | /usr/bin/awk '{print $1}')"
    [ "$manifest_sha256" = "$SHA256_VCPKG_FIXED_ARCHIVE_ACQUISITION" ] \
        || die "vcpkg fixed-archive acquisition manifest differs from its pin"
    while IFS='|' read -r name size digest url hosts extra; do
        [ -n "$name" ] && [ -n "$size" ] && [ -n "$digest" ] \
            && [ -n "$url" ] && [ -n "$hosts" ] && [ -z "$extra" ] \
            || die "vcpkg fixed-archive acquisition manifest has a malformed record"
        case "$name" in
            "vcpkg-distfiles/libsodium-${LIBSODIUM_VERSION}.tar.gz" \
            | "vcpkg-distfiles/libvpx-${LIBVPX_SOURCE_REF}.tar.gz" \
            | "vcpkg-distfiles/opus-v${OPUS_VERSION}.tar.gz")
                ;;
            vcpkg-distfiles/windows-tools/*)
                tool_name="${name#vcpkg-distfiles/windows-tools/}"
                [ -n "$tool_name" ] && [ -z "${acquisition_tools[$tool_name]+x}" ] \
                    || die "vcpkg fixed-archive manifest has a duplicate tool name"
                acquisition_tools["$tool_name"]=1
                ;;
            *)
                die "vcpkg fixed-archive manifest has an unexpected destination: $name"
                ;;
        esac
        VCPKG_FIXED_ARCHIVE_ARGS+=(--entry "$name" "$url" "$size" "$digest" "$hosts")
        count=$((count + 1))
    done <"$VCPKG_FIXED_ARCHIVE_MANIFEST"
    [ "$count" -eq 35 ] \
        || die "vcpkg fixed-archive acquisition manifest must contain exactly 35 records"
    while read -r tool_hash tool_name tool_extra; do
        [ -n "$tool_hash" ] && [ -n "$tool_name" ] && [ -z "$tool_extra" ] \
            || die "libvpx Windows tool manifest has a malformed record"
        case "$tool_hash" in
            *[!0-9a-f]*|'') die "libvpx Windows tool manifest has a malformed SHA-512" ;;
        esac
        [ "${#tool_hash}" -eq 128 ] \
            || die "libvpx Windows tool manifest has a malformed SHA-512 length"
        [ -n "${acquisition_tools[$tool_name]+x}" ] \
            || die "vcpkg fixed-archive manifest omits Windows tool: $tool_name"
        unset 'acquisition_tools[$tool_name]'
    done <"$REPO_ROOT/res/vcpkg/libvpx/windows-tools.sha512"
    [ "${#acquisition_tools[@]}" -eq 0 ] \
        || die "vcpkg fixed-archive manifest adds a noncanonical Windows tool"
    [ "$(/usr/bin/sha256sum "$VCPKG_FIXED_ARCHIVE_MANIFEST" | /usr/bin/awk '{print $1}')" \
       = "$manifest_sha256" ] \
        || die "vcpkg fixed-archive acquisition manifest changed while loading"
    readonly -a VCPKG_FIXED_ARCHIVE_ARGS
}

archive_bundle_tool() {
    local kind="$1" root="$2" command="$3" staging="$4" helper_sha256="$5" builder="$6"
    local -a archive_args=()
    shift 6
    case "$kind" in
        android-build) archive_args=("${ANDROID_BUILD_FIXED_ARCHIVE_ARGS[@]}") ;;
        android-emulator) archive_args=("${ANDROID_EMULATOR_FIXED_ARCHIVE_ARGS[@]}") ;;
        flutter-peer) archive_args=("${FLUTTER_PEER_FIXED_ARCHIVE_ARGS[@]}") ;;
        flutter-test) archive_args=("${FLUTTER_TEST_FIXED_ARCHIVE_ARGS[@]}") ;;
        next-rust) archive_args=("${NEXT_RUST_ARGS[@]}") ;;
        rust-android-x86) archive_args=("${RUST_ANDROID_X86_FIXED_ARCHIVE_ARGS[@]}") ;;
        rust-test) archive_args=("${RUST_TEST_FIXED_ARCHIVE_ARGS[@]}") ;;
        systemd) archive_args=("${SYSTEMD_SMOKE_IMAGE_ARGS[@]}") ;;
        toolchain) archive_args=("${FIXED_ARCHIVE_ARGS[@]}") ;;
        vcpkg) archive_args=("${VCPKG_FIXED_ARCHIVE_ARGS[@]}") ;;
        windows-check) archive_args=("${WINDOWS_CHECK_FIXED_ARCHIVE_ARGS[@]}") ;;
        windows-golden) archive_args=("${WINDOWS_GOLDEN_FIXED_ARCHIVE_ARGS[@]}") ;;
        windows-evaluation) archive_args=("${WINDOWS_EVALUATION_ARGS[@]}") ;;
        windows-vs-layout) archive_args=("${WINDOWS_VS_LAYOUT_ARGS[@]}") ;;
        wix) archive_args=("${WIX_NUGET_FIXED_ARCHIVE_ARGS[@]}") ;;
        *) die "unknown fixed-archive bundle kind: $kind" ;;
    esac
    /usr/bin/python3 -I -S "$FIXED_ARCHIVE_HELPER" "$command" \
        --online "$root" --staging "$staging" \
        --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
        --builder-id "$builder" --helper-sha256 "$helper_sha256" \
        "${archive_args[@]}" "$@"
}

retire_archive_bundle_staging() {
    local staging="$1" expected_identity="$2"
    /usr/bin/python3 "$LIB_DIR/verify-private-tree-closure.py" \
        --remove-private-root "$staging" --expected-identity "$expected_identity"
    [ ! -e "$staging" ] && [ ! -L "$staging" ] \
        || die "fixed-archive transaction staging remains after retirement"
}

reconcile_archive_bundle_transactions() {
    local kind="$1" root="$2" prefix="$3" helper_sha256="$4" builder="$5"
    local staging staging_identity restore_nullglob=0
    local -a transactions=()
    if ! shopt -q nullglob; then
        shopt -s nullglob
        restore_nullglob=1
    fi
    transactions=("$root"/"$prefix".*)
    [ "$restore_nullglob" -eq 0 ] || shopt -u nullglob
    for staging in "${transactions[@]}"; do
        [ -d "$staging" ] && [ ! -L "$staging" ] \
            || die "fixed-archive transaction path is not one real directory: $staging"
        staging_identity="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
        if [ -e "$staging/state.json" ] || [ -L "$staging/state.json" ]; then
            archive_bundle_tool "$kind" "$root" reconcile "$staging" "$helper_sha256" "$builder"
        fi
        retire_archive_bundle_staging "$staging" "$staging_identity"
    done
}

stage_archive_bundle() {
    local kind="$1" root="$2" prefix="$3" label="$4"
    local builder="${5:-$ANDROID_BUILDER_CONFIG_ID}"
    local builder_role="${6:-android-builder}"
    local lock_fd helper_sha256 staging staging_identity action
    local producer_status=0 verification_status=0 publication_status=0
    load_image "$builder_role"
    [ -f "$FIXED_ARCHIVE_HELPER" ] && [ ! -L "$FIXED_ARCHIVE_HELPER" ] \
        || die "fixed-archive helper is not one real source file"
    helper_sha256="$(/usr/bin/sha256sum "$FIXED_ARCHIVE_HELPER" | /usr/bin/awk '{print $1}')"
    exec {lock_fd}<"$root" \
        || die "cannot open the publication root for fixed-archive transaction locking"
    "$FLOCK_BIN" --exclusive --nonblock "$lock_fd" \
        || die "another fixed-archive transaction owns the publication root"
    reconcile_archive_bundle_transactions "$kind" "$root" "$prefix" "$helper_sha256" "$builder"
    staging="$(umask 077 && /usr/bin/mktemp -d "$root/$prefix.XXXXXXXXXX")" \
        || die "cannot create private fixed-archive transaction staging"
    staging_identity="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
    action="$(archive_bundle_tool "$kind" "$root" prepare "$staging" "$helper_sha256" "$builder")" \
        || die "cannot prepare fixed-archive transaction"
    case "$action" in
        complete)
            archive_bundle_tool "$kind" "$root" reconcile "$staging" "$helper_sha256" "$builder" \
                || die "cannot reconcile complete fixed-archive transaction"
            retire_archive_bundle_staging "$staging" "$staging_identity"
            "$FLOCK_BIN" --unlock "$lock_fd" \
                || die "cannot release the fixed-archive transaction lock"
            exec {lock_fd}<&-
            log "all $label are present and exact"
            return 0
            ;;
        acquire) ;;
        *) die "fixed-archive transaction returned an unknown action: $action" ;;
    esac
    log "acquiring missing $label through the private transaction"
    if [ "$kind" = rust-test ]; then
        online_docker_run_archive_acquisition \
            --env "RUSTDESK_RUST_TEST_SIZE=$SIZE_RUST_1_75" \
            --env "RUSTDESK_RUST_TEST_SHA256=$SHA256_RUST_1_75" \
            --env "RUSTDESK_RUST_TEST_VERSION=$RUST_VERSION" \
            --mount "type=bind,source=$staging/output,target=/outputs" \
            "$(online_fetch_builder_runtime_ref "$builder")" \
            /bin/bash --noprofile --norc -euo pipefail -c '
                umask 077
                output="/outputs/rust-${RUSTDESK_RUST_TEST_VERSION}.tar.xz"
                /usr/bin/curl --disable --proto "=https" --proto-redir "=https" \
                    --tlsv1.2 --fail --silent --show-error --location --max-redirs 0 \
                    --max-time 300 --speed-time 60 --speed-limit 1024 \
                    --max-filesize "$RUSTDESK_RUST_TEST_SIZE" --output "$output" \
                    "https://static.rust-lang.org/dist/rust-${RUSTDESK_RUST_TEST_VERSION}.0-x86_64-unknown-linux-gnu.tar.xz"
                [ "$(/usr/bin/stat -c %s -- "$output")" = "$RUSTDESK_RUST_TEST_SIZE" ]
                printf "%s  %s\n" "$RUSTDESK_RUST_TEST_SHA256" "$output" \
                    | /usr/bin/sha256sum -c -
                /bin/chmod 0400 "$output"
            ' || producer_status=$?
    elif [ "$kind" = windows-vs-layout ]; then
        online_docker_run_archive_acquisition \
            --mount "type=bind,source=$VS_LAYOUT_HELPER,target=/authority/windows-vs-layout.py,readonly" \
            --mount "type=bind,source=$VS_LAYOUT_MANIFEST,target=/authority/windows-vs-layout.tsv,readonly" \
            --mount "type=bind,source=${VS_LAYOUT_MANIFEST%.tsv}-intermediates.pem,target=/authority/windows-vs-layout-intermediates.pem,readonly" \
            --mount "type=bind,source=$staging/output,target=/outputs" \
            "$(online_fetch_builder_runtime_ref "$builder")" \
            /usr/bin/python3 -I -S /authority/windows-vs-layout.py acquire \
                --manifest /authority/windows-vs-layout.tsv \
                --output /outputs/vs-buildtools.layout.tar \
            || producer_status=$?
    else
        online_docker_run_archive_acquisition \
            --mount "type=bind,source=$FIXED_ARCHIVE_HELPER,target=/online-fixed-archive-output.py,readonly" \
            --mount "type=bind,source=$staging/state.json,target=/state.json,readonly" \
            --mount "type=bind,source=$staging/output,target=/outputs" \
            "$(online_fetch_builder_runtime_ref "$builder")" \
            /usr/bin/python3 -I -S /online-fixed-archive-output.py acquire \
                --state /state.json --output /outputs \
                --builder-id "$builder" --helper-sha256 "$helper_sha256" \
            || producer_status=$?
    fi
    if [ "$producer_status" -eq 0 ]; then
        archive_bundle_tool "$kind" "$root" verify "$staging" "$helper_sha256" "$builder" \
            || verification_status=$?
    fi
    if [ "$producer_status" -eq 0 ] && [ "$verification_status" -eq 0 ]; then
        archive_bundle_tool "$kind" "$root" publish "$staging" "$helper_sha256" "$builder" \
            || publication_status=$?
    fi
    archive_bundle_tool "$kind" "$root" reconcile "$staging" "$helper_sha256" "$builder" \
        || die "fixed-archive transaction is incoherent and was preserved at $staging"
    retire_archive_bundle_staging "$staging" "$staging_identity"
    "$FLOCK_BIN" --unlock "$lock_fd" \
        || die "cannot release the fixed-archive transaction lock"
    exec {lock_fd}<&-
    [ "$producer_status" -eq 0 ] || die "fixed-archive acquisition failed"
    [ "$verification_status" -eq 0 ] || die "fixed-archive host verification failed"
    [ "$publication_status" -eq 0 ] || die "fixed-archive publication failed"
    log "$label acquired, verified, and no-clobber published"
}

# Create a directory below ./online/candidates if it is absent, and refuse one that is not private.
require_candidate_directory() {
    local directory
    for directory in "$ONLINE_CANDIDATE_ROOT" "$1"; do
        [ -e "$directory" ] || [ -L "$directory" ] || /usr/bin/install -d -m 0700 -- "$directory"
        [ -d "$directory" ] && [ ! -L "$directory" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%d' -- "$directory")" = \
                 "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700:$(/usr/bin/stat -c '%d' -- "$ONLINE_DIR")" ] \
            || die "the candidate directory is not private: $directory"
    done
}

stage_fixed_archives() {
    stage_archive_bundle toolchain "$ONLINE_DIR" .rustdesk-fixed-archives \
        "fixed toolchain and installer archives"
}

stage_windows_check_inputs() {
    stage_archive_bundle windows-check "$ONLINE_DIR" .rustdesk-windows-check-archive \
        "pinned Rust standard library for Windows"
}

stage_windows_golden_inputs() {
    stage_archive_bundle windows-golden "$ONLINE_DIR" .rustdesk-windows-golden-archives \
        "pinned vcpkg tool for Windows"
    /usr/bin/python3 -I -S "$VS_LAYOUT_HELPER" self-test
    verify_sha256 "$VS_LAYOUT_MANIFEST" "$SHA256_VS_LAYOUT_MANIFEST"
    /usr/bin/grep -Fxq "# For windows-vs-layout.tsv with SHA-256 $SHA256_VS_LAYOUT_MANIFEST" "$VS_LAYOUT_RECORD" \
        || die "the list of Build Tools files changed; run authenticate-windows-vs-layout.py on the new files"
    stage_archive_bundle windows-vs-layout "$ONLINE_DIR" .rustdesk-windows-vs-layout \
        "pinned Visual Studio Build Tools layout"
}

# Only the Windows VMs read the medium, so it stays outside ./online/inputs and its pinned digest.
stage_windows_evaluation_media() {
    require_candidate_directory "$WINDOWS_EVALUATION_ROOT"
    stage_archive_bundle windows-evaluation "$WINDOWS_EVALUATION_ROOT" .rustdesk-windows-evaluation \
        "pinned Windows evaluation medium"
}

# Beside the present compiler, which stays in use until the move to this one is done.
stage_next_rust() {
    require_candidate_directory "$NEXT_RUST_ROOT"
    stage_archive_bundle next-rust "$NEXT_RUST_ROOT" .rustdesk-next-rust "pinned archives of the next Rust compiler"
}

stage_rust_test_inputs() {
    load_image deb-builder
    stage_archive_bundle rust-test "$ONLINE_DIR" .rustdesk-rust-test-archive \
        "pinned Rust test toolchain archive" "$DEB_BUILDER_CONFIG_ID" deb-builder
    vendor_cargo
}

stage_flutter_test_inputs() {
    load_image android-builder
    stage_archive_bundle flutter-test "$ONLINE_DIR" .rustdesk-flutter-test-archive \
        "pinned Flutter test toolchain archive" "$ANDROID_BUILDER_CONFIG_ID" android-builder
    load_image deb-builder
    vendor_cargo
    build_frb_codegen reproduce
    stage_pub_cache
}

# Everything in ./online/inputs that a change of FLUTTER_VERSION replaces. It never removes an input: a person moves superseded ones aside first.
stage_flutter_inputs() {
    local superseded
    superseded="$(/usr/bin/find "$ONLINE_DIR" -mindepth 1 -maxdepth 1 \
        \( -name 'flutter-[0-9]*.tar.xz' ! -name "flutter-$FLUTTER_VERSION.tar.xz" \
           -o -name 'flutter-windows-[0-9]*.zip' ! -name "flutter-windows-$FLUTTER_VERSION.zip" \) -printf '%f ')"
    [ -z "$superseded" ] || die "move the superseded SDKs out of ./online/inputs first: $superseded"
    load_image deb-builder
    load_image android-builder
    load_image win-helper
    # This one refuses a stale tree, so it comes before the long downloads.
    stage_android_sdk
    stage_fixed_archives
    stage_pub_cache
    stage_windows_engine
    stage_flutter_pub_cache
    verify_online_glob_cardinality
    log "the inputs of Flutter $FLUTTER_VERSION are complete"
}

prepare_android_emulator_candidate_root() {
    local directory
    for directory in "$ONLINE_CANDIDATE_ROOT" "$ANDROID_EMULATOR_CANDIDATE_ROOT"; do
        if [ -e "$directory" ] || [ -L "$directory" ]; then
            [ -d "$directory" ] && [ ! -L "$directory" ] \
                || die "Android Emulator candidate root is not one real directory: $directory"
        else
            /usr/bin/install -d -m 0700 -- "$directory"
        fi
        [ "$(/usr/bin/stat -c '%u:%g:%a' -- "$directory")" \
          = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
            || die "Android Emulator candidate root is not acquisition-identity-owned mode 0700: $directory"
        [ "$(/usr/bin/stat -c '%d' -- "$directory")" \
          = "$(/usr/bin/stat -c '%d' -- "$ONLINE_DIR")" ] \
            || die "Android Emulator candidate root is not on the online-state filesystem: $directory"
    done
}

stage_android_emulator_inputs_candidate() {
    local obsolete
    prepare_android_emulator_candidate_root
    stage_archive_bundle android-emulator "$ANDROID_EMULATOR_CANDIDATE_ROOT" \
        .rustdesk-android-emulator-archives \
        "pinned Android Emulator runtime candidate archives" \
        "$ANDROID_BUILDER_CONFIG_ID" android-builder
    obsolete="$ANDROID_EMULATOR_CANDIDATE_ROOT/arm64-v8a-${ANDROID_EMULATOR_SYSTEM_IMAGE_API}_r${ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE_REVISION}.zip"
    if [ -e "$obsolete" ] || [ -L "$obsolete" ]; then
        [ -f "$obsolete" ] && [ ! -L "$obsolete" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a:%h:%s' -- "$obsolete")" = \
                 "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:400:1:$SIZE_ANDROID_EMULATOR_SYSTEM_IMAGE_ARM64" ] \
            || die "obsolete ARM64 emulator candidate is not the exact retired archive"
        verify_sha256 "$obsolete" "$SHA256_ANDROID_EMULATOR_SYSTEM_IMAGE_ARM64"
        /usr/bin/rm -- "$obsolete" \
            || die "cannot retire the exact obsolete ARM64 emulator candidate"
        [ ! -e "$obsolete" ] && [ ! -L "$obsolete" ] \
            || die "obsolete ARM64 emulator candidate remains after retirement"
        log "retired the exact obsolete ARM64 emulator candidate after x86_64 publication"
    fi
}

stage_rust_android_x86_input_candidate() {
    prepare_android_emulator_candidate_root
    stage_archive_bundle rust-android-x86 "$ANDROID_EMULATOR_CANDIDATE_ROOT" \
        .rustdesk-rust-android-x86-archive \
        "pinned Rust x86_64 Android emulator-test archive" \
        "$ANDROID_BUILDER_CONFIG_ID" android-builder
}

stage_flutter_peer_archives() {
    load_flutter_peer_fixed_archive_manifest
    stage_archive_bundle flutter-peer "$ONLINE_DIR" \
        .rustdesk-flutter-peer-archives \
        "pinned Linux full-peer vcpkg/Xvfb/AT-SPI inputs" \
        "$ANDROID_BUILDER_CONFIG_ID" android-builder
}

stage_flutter_peer_inputs() {
    stage_flutter_peer_archives
    load_image deb-builder
    stage_vcpkg_distfiles
    log "Linux full-peer acquisition inputs are exact and no-clobber published"
}

stage_android_build_inputs() {
    load_image android-builder
    stage_archive_bundle android-build "$ONLINE_DIR" \
        .rustdesk-android-build-archives \
        "pinned Android build toolchain archives" \
        "$ANDROID_BUILDER_CONFIG_ID" android-builder
    load_image deb-builder
    vendor_cargo
    build_frb_codegen reproduce
    stage_pub_cache
    stage_vcpkg_distfiles
    stage_android_ndk
    stage_cargo_ndk
    stage_android_sdk
    log "canonical Android producer outputs are acquired and individually checked; no-NIC workload transport remains separate"
}

maintenance_discover_android_emulator_inputs() {
    local builder="$ANDROID_BUILDER_CONFIG_ID"
    load_image android-builder
    [ -f "$ANDROID_EMULATOR_DISCOVERY_HELPER" ] \
        && [ ! -L "$ANDROID_EMULATOR_DISCOVERY_HELPER" ] \
        || die "Android Emulator discovery helper is absent or ambiguous"
    online_docker_run_offline \
        --mount "type=bind,source=$ANDROID_EMULATOR_DISCOVERY_HELPER,target=/authority/discover-android-emulator-inputs.py,readonly,bind-recursive=disabled" \
        "$(online_fetch_builder_runtime_ref "$builder")" \
        /usr/bin/python3 -I -S /authority/discover-android-emulator-inputs.py \
            --self-test
    online_docker_run_large_archive_discovery \
        --mount "type=bind,source=$ANDROID_EMULATOR_DISCOVERY_HELPER,target=/authority/discover-android-emulator-inputs.py,readonly,bind-recursive=disabled" \
        "$(online_fetch_builder_runtime_ref "$builder")" \
        /usr/bin/python3 -I -S /authority/discover-android-emulator-inputs.py \
            --discover
}

maintenance_discover_rust_android_x86_input() {
    local builder="$ANDROID_BUILDER_CONFIG_ID"
    load_image android-builder
    [ -f "$RUST_ANDROID_X86_DISCOVERY_HELPER" ] \
        && [ ! -L "$RUST_ANDROID_X86_DISCOVERY_HELPER" ] \
        || die "Rust Android x86 discovery helper is absent or ambiguous"
    online_docker_run_offline \
        --mount "type=bind,source=$RUST_ANDROID_X86_DISCOVERY_HELPER,target=/authority/discover-rust-android-x86-input.py,readonly,bind-recursive=disabled" \
        "$(online_fetch_builder_runtime_ref "$builder")" \
        /usr/bin/python3 -I -S /authority/discover-rust-android-x86-input.py \
            --self-test
    online_docker_run_large_archive_discovery \
        --mount "type=bind,source=$RUST_ANDROID_X86_DISCOVERY_HELPER,target=/authority/discover-rust-android-x86-input.py,readonly,bind-recursive=disabled" \
        "$(online_fetch_builder_runtime_ref "$builder")" \
        /usr/bin/python3 -I -S /authority/discover-rust-android-x86-input.py \
            --discover
}

# Learn which files Gradle needs and publish their authenticated list, never the files.
maintenance_discover_gradle_dependencies() {
    local builder="$ANDROID_BUILDER_CONFIG_ID" runtime name status=0
    local sdk="$ONLINE_DIR/flutter-$FLUTTER_VERSION.tar.xz"
    local work="$ONLINE_FETCH_TMP/gradle-discovery" checks="$ONLINE_FETCH_TMP/gradle-checks"
    local output="$ONLINE_CANDIDATE_ROOT/gradle-dependencies"
    local -a sdk_args=() pub_cache_mounts=()
    load_image android-builder
    runtime="$(online_fetch_builder_runtime_ref "$builder")"
    prepare_gradle_source
    verify_sha256 "$sdk" "$SHA256_FLUTTER_LINUX"
    verify_sha256 "$ONLINE_DIR/rust-$RUST_VERSION.tar.xz" "$SHA256_RUST_1_75"
    verify_sha256 "$ONLINE_DIR/llvm-$LLVM_VERSION.tar.xz" "$SHA256_LLVM_15_0_6"
    [ "$(pub_cache_output_tool check-complete --online "$ONLINE_DIR" \
          --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID")" = \
      "sha256=$SHA256_PUB_CACHE_CLOSURE_V1" ] \
        || die "the Pub cache for Gradle discovery differs from its pin: $ONLINE_DIR/pub-cache"
    mapfile -d '' pub_cache_mounts < <(pub_cache_mount_args "$ONLINE_DIR/pub-cache" /online/pub-cache \
        "$ONLINE_FETCH_UID" "$ONLINE_FETCH_GID")
    mapfile -d '' sdk_args < <(android_sdk_output_args "$builder")
    prepare_gradle_jvm_input_projections "${sdk_args[@]}"
    /usr/bin/install -d -m 0700 "$work" "$checks"
    online_docker run --rm --pull=never --network=bridge --read-only \
        --user "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID" \
        --cap-drop=ALL --security-opt=no-new-privileges \
        --pids-limit=2048 --memory=7g --memory-swap=7g --cpus=4 \
        --tmpfs /tmp:rw,exec,nosuid,nodev,mode=1777,size=512m \
        --mount "type=bind,source=$ONLINE_DIR,target=/online,readonly,bind-recursive=disabled" \
        "${pub_cache_mounts[@]}" \
        --mount "type=bind,source=$GRADLE_SDK_PROJECTION,target=/sdk,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$sdk,target=/inputs/flutter.tar.xz,readonly" \
        --mount "type=bind,source=$ONLINE_DIR/rust-$RUST_VERSION.tar.xz,target=/inputs/rust.tar.xz,readonly" \
        --mount "type=bind,source=$ONLINE_DIR/llvm-$LLVM_VERSION.tar.xz,target=/inputs/llvm.tar.xz,readonly" \
        --mount "type=bind,source=$GRADLE_SOURCE_AUTHORITY,target=/source,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$GRADLE_SOURCE_AUTHORITY/scripts/discover-gradle-dependencies.sh,target=/authority/discover.sh,readonly" \
        --mount "type=bind,source=$GRADLE_SOURCE_AUTHORITY/scripts/pins.env,target=/authority/pins.env,readonly" \
        --mount "type=bind,source=$work,target=/work,bind-recursive=disabled" \
        --workdir /work "$runtime" \
        /usr/bin/timeout --signal=TERM --kill-after=10s 2400 \
        /bin/bash --noprofile --norc /authority/discover.sh || status=$?
    [ "$status" -eq 0 ] || die "Gradle discovery build failed with status $status"
    # The cache is data from here on: this container runs nothing that Gradle downloaded.
    online_docker_run_archive_acquisition \
        --mount "type=bind,source=$GRADLE_SOURCE_AUTHORITY/scripts/authenticate-gradle-dependencies.py,target=/authority/authenticate.py,readonly" \
        --mount "type=bind,source=$GRADLE_SOURCE_AUTHORITY/flutter/android/gradle/signing-keys.tsv,target=/authority/signing-keys.tsv,readonly" \
        --mount "type=bind,source=$sdk,target=/inputs/flutter.tar.xz,readonly" \
        --mount "type=bind,source=$work/gradle-home/caches/modules-2/files-2.1,target=/cache,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$checks,target=/checks,bind-recursive=disabled" \
        "$runtime" /usr/bin/python3 -I -S /authority/authenticate.py --cache /cache --work /checks/work \
            --flutter-sdk /inputs/flutter.tar.xz --keys /authority/signing-keys.tsv \
            --accept-new-keys /checks/signing-keys.tsv --output /checks/verification-metadata.xml \
        || die "a Gradle dependency could not be authenticated"
    verify_gradle_source_unchanged
    retire_gradle_source_build
    verify_gradle_jvm_input_projections "${sdk_args[@]}" \
        || die "Gradle discovery inputs changed"
    retire_gradle_jvm_input_projections
    /usr/bin/install -d -m 0700 "$output"
    # A person checks both lists, and above all each "NEW KEY" that the tool printed, before a commit.
    for name in signing-keys.tsv verification-metadata.xml; do
        /usr/bin/install -m 0400 "$checks/$name" "$output/.$name.new"
        /usr/bin/sync -- "$output/.$name.new"
        /usr/bin/mv -T -- "$output/.$name.new" "$output/$name"
        printf 'GRADLE_DEPENDENCIES=pass sha256=%s path=online/candidates/gradle-dependencies/%s\n' \
            "$(/usr/bin/sha256sum "$output/$name" | /usr/bin/awk '{print $1}')" "$name"
    done
}

stage_vcpkg_fixed_archives() {
    load_vcpkg_fixed_archive_manifest
    stage_archive_bundle vcpkg "$ONLINE_DIR" .rustdesk-vcpkg-fixed-archives \
        "fixed native port sources and Windows tool archives"
}

require_image_pin() {
    local name="$1" value="${!1:-}"
    [ -n "$value" ] || die "pins.env is missing $name"
    [ "$value" != "$SHA_PENDING" ] || die "$name is not established"
}

# What an image is called, below ./online/inputs, with the SHA-256 of that archive and the ID of the image.
image() {
    case "$1" in
        deb-builder) printf '%s\n' build-images/deb-builder "$SHA256_DEB_BUILDER_IMAGE_ARCHIVE" "$DEB_BUILDER_IMAGE_ID" ;;
        android-builder) printf '%s\n' build-images/android-builder "$SHA256_ANDROID_BUILDER_IMAGE_ARCHIVE" "$ANDROID_BUILDER_IMAGE_ID" ;;
        win-helper) printf '%s\n' build-images/win-helper "$SHA256_WIN_HELPER_IMAGE_ARCHIVE" "$WIN_HELPER_IMAGE_ID" ;;
        devcheck) printf '%s\n' verifier-images/devcheck "$SHA256_DEV_CHECK_IMAGE_ARCHIVE" "$DEV_CHECK_IMAGE_ID" ;;
        apple-check) printf '%s\n' verifier-images/apple-check "$SHA256_APPLE_CHECK_IMAGE_ARCHIVE" "$APPLE_CHECK_IMAGE_ID" ;;
        *) die "there is no image $1" ;;
    esac
}

load_image() {
    local pins
    mapfile -t pins < <(image "$1")
    [ "${#pins[@]}" -eq 3 ] || die "there is no image $1"
    online_docker image inspect "${pins[2]}" >/dev/null 2>&1 \
        || env -i PATH=/usr/bin:/bin HOME="$ONLINE_FETCH_TMP" DOCKER_HOST="$ONLINE_FETCH_DOCKER_HOST" \
            DOCKER_CONFIG="$ONLINE_FETCH_DOCKER_CONFIG" /usr/bin/python3 -B -I -S "$SCRIPT_DIR/load-image.py" \
            "$ONLINE_DIR/${pins[0]}.docker.tar.gz" "${pins[1]}" "${pins[2]}" \
        || die "the image $1 cannot be loaded"
}

# Make an image from its Dockerfile, with the network, and store it as a candidate. It is used when its archive lies where image()
# says and its values are in pins.env. The first three take the packages that Ubuntu has today, the others those of a fixed day.
build_image() {
    local role="$1" directory="$ONLINE_CANDIDATE_ROOT/images" archive config arguments=()
    archive="$directory/$role.docker.tar.gz"
    [ ! -e "$archive" ] || die "there is one already: $archive"
    case "$role" in
        deb-builder)
            arguments=(--build-arg "BASE_DIGEST=$SHA256_BASEIMAGE_UBUNTU_1804" --build-arg "SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH_PIN") ;;
        android-builder | win-helper)
            arguments=(--build-arg "BASE_DIGEST=$SHA256_BASEIMAGE_UBUNTU_2404" --build-arg "SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH_PIN") ;;
        devcheck)
            arguments=(--build-arg "BASE_IMAGE_REF=rust:1.75-slim@$DEV_CHECK_BASE_IMAGE_ID"
                --build-arg "DEV_CHECK_DEBIAN_SNAPSHOT=$DEV_CHECK_DEBIAN_SNAPSHOT"
                --build-arg "DEV_CHECK_SECURITY_SNAPSHOT=$DEV_CHECK_SECURITY_SNAPSHOT"
                --build-arg "DEV_CHECK_DOCKERFILE_SHA256=$SHA256_DEV_CHECK_DOCKERFILE"
                --build-arg "DEV_CHECK_DPKG_MANIFEST_SHA256=$SHA256_DEV_CHECK_DPKG_MANIFEST"
                --build-arg "SOURCE_DATE_EPOCH=$DEV_CHECK_SOURCE_DATE_EPOCH") ;;
        apple-check)
            # It stands on the other image, whose archive has the layout that BuildKit reads.
            load_image devcheck
            /usr/bin/mkdir "$ONLINE_FETCH_TMP/devcheck"
            /usr/bin/tar -xzf "$ONLINE_DIR/verifier-images/devcheck.docker.tar.gz" -C "$ONLINE_FETCH_TMP/devcheck"
            arguments=(--build-context
                "rd-devcheck@$DEV_CHECK_IMAGE_ID=oci-layout://$ONLINE_FETCH_TMP/devcheck@$DEV_CHECK_IMAGE_MANIFEST_ID"
                --build-arg "DEV_CHECK_IMAGE_REF=rd-devcheck@$DEV_CHECK_IMAGE_ID"
                --build-arg "DEV_CHECK_IMAGE_ID=$DEV_CHECK_IMAGE_ID"
                --build-arg "DEV_CHECK_IMAGE_MANIFEST_ID=$DEV_CHECK_IMAGE_MANIFEST_ID"
                --build-arg "APPLE_CHECK_DOCKERFILE_SHA256=$SHA256_APPLE_CHECK_DOCKERFILE"
                --build-arg "APPLE_CHECK_DPKG_MANIFEST_SHA256=$SHA256_APPLE_CHECK_DPKG_MANIFEST"
                --build-arg "APPLE_TOOLCHAIN_RELEASE_HELPER_SHA256=$SHA256_APPLE_TOOLCHAIN_RELEASE_HELPER"
                --build-arg "APPLE_TOOLCHAIN_PROVENANCE_HELPER_SHA256=$SHA256_APPLE_TOOLCHAIN_PROVENANCE_HELPER"
                --build-arg "APPLE_TOOLCHAIN_TREE_SHA256=$APPLE_TOOLCHAIN_TREE_SHA256"
                --build-arg "APPLE_TOOLCHAIN_FILES=$APPLE_TOOLCHAIN_FILES"
                --build-arg "APPLE_TOOLCHAIN_DIRECTORIES=$APPLE_TOOLCHAIN_DIRECTORIES"
                --build-arg "APPLE_TOOLCHAIN_CONTENT_BYTES=$APPLE_TOOLCHAIN_CONTENT_BYTES"
                --build-arg "SOURCE_DATE_EPOCH=$APPLE_CHECK_SOURCE_DATE_EPOCH") ;;
        *) die "there is no image $role" ;;
    esac
    # Without a record of the build in it, the same content gives the same ID.
    online_buildx_build --network=default --no-cache --platform=linux/amd64 --provenance=false \
        --output=type=docker,rewrite-timestamp=true "${arguments[@]}" --tag "rustdesk-$role" \
        --file "$SCRIPT_DIR/Dockerfile.$role" "$SCRIPT_DIR" || die "the image $role cannot be built"
    /usr/bin/install -d -m 0700 -- "$ONLINE_CANDIDATE_ROOT" "$directory"
    online_docker image save "rustdesk-$role" | /usr/bin/gzip -n >"$archive.part" || die "the image $role cannot be stored"
    /usr/bin/chmod 0400 "$archive.part"
    /usr/bin/mv -T -- "$archive.part" "$archive"
    config="$(/usr/bin/tar -xzOf "$archive" manifest.json \
        | /usr/bin/python3 -I -c 'import json, sys; print(json.load(sys.stdin)[0]["Config"].rpartition("/")[2])')"
    printf '%s\n' "$archive" "the values for pins.env:" "archive  $(/usr/bin/sha256sum "$archive" | /usr/bin/cut -d' ' -f1)" \
        "bytes    $(/usr/bin/stat -c %s "$archive")" "image    $(online_docker image inspect --format '{{.Id}}' "rustdesk-$role")" \
        "config   sha256:$config"
}

maintenance_stage_polkit_runtime_candidate() {
    require_image_pin POLKIT_RUNTIME_VERSION
    require_image_pin POLKIT_RUNTIME_SIZE
    require_image_pin POLKIT_RUNTIME_SHA256
    local output="$ONLINE_FETCH_TMP/polkit-runtime-output"
    local parent="$ONLINE_CANDIDATE_ROOT/polkit-runtime"
    local part="$parent/.polkit-runtime-candidate.tar.gz.part"
    local candidate="$parent/polkit-runtime-candidate.tar.gz"
    local archive_size archive_sha package_count
    [[ "$POLKIT_RUNTIME_VERSION" =~ ^[0-9A-Za-z.+:~\-]+$ ]] \
        || die 'polkit package version or size pin differs from publisher discovery'
    for directory in "$ONLINE_CANDIDATE_ROOT" "$parent"; do
        if [ ! -e "$directory" ] && [ ! -L "$directory" ]; then
            /usr/bin/install -d -m 0700 -- "$directory"
        fi
        [ -d "$directory" ] && [ ! -L "$directory" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' "$directory")" \
                = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
            || die "polkit candidate directory authority differs: $directory"
    done
    [ ! -e "$candidate" ] && [ ! -L "$candidate" ] \
        && [ ! -e "$part" ] && [ ! -L "$part" ] \
        || die 'polkit candidate or staging already exists; inspect it before another acquisition'
    /usr/bin/install -d -m 0700 -- "$output"
    load_image devcheck
    online_docker_run_archive_acquisition \
        --mount "type=bind,source=$SCRIPT_DIR/stage-polkit-runtime-candidate.sh,target=/stage-polkit-runtime-candidate.sh,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$output,target=/outputs,bind-recursive=disabled" \
        --env "POLKIT_RUNTIME_UID=$ONLINE_FETCH_UID" \
        --env "POLKIT_RUNTIME_GID=$ONLINE_FETCH_GID" \
        --env "POLKIT_DEV_CHECK_IMAGE_ID=$DEV_CHECK_IMAGE_ID" \
        --env "POLKIT_DEBIAN_SNAPSHOT=$DEV_CHECK_DEBIAN_SNAPSHOT" \
        --env "POLKIT_SECURITY_SNAPSHOT=$DEV_CHECK_SECURITY_SNAPSHOT" \
        --env "POLKIT_PACKAGE=polkitd" \
        --env "POLKIT_VERSION=$POLKIT_RUNTIME_VERSION" \
        --env "POLKIT_SIZE=$POLKIT_RUNTIME_SIZE" \
        --env "POLKIT_SHA256=$POLKIT_RUNTIME_SHA256" \
        "$DEV_CHECK_IMAGE_ID" \
        /bin/bash --noprofile --norc /stage-polkit-runtime-candidate.sh /outputs \
        || die 'signed polkit package candidate acquisition failed'
    [ -f "$output/manifest.tsv" ] && [ ! -L "$output/manifest.tsv" ] \
        && [ -f "$output/contract" ] && [ ! -L "$output/contract" ] \
        && [ -d "$output/packages" ] && [ ! -L "$output/packages" ] \
        || die 'polkit candidate output inventory differs'
    package_count="$(/usr/bin/find "$output/packages" -maxdepth 1 -type f -name '*.deb' \
        | /usr/bin/wc -l)"
    [ "$package_count" -gt 0 ] && [ "$package_count" -le 96 ] \
        && [ "$package_count" -eq "$(/usr/bin/wc -l < "$output/manifest.tsv")" ] \
        || die 'polkit candidate manifest cardinality differs'
    (
        cd "$output"
        /usr/bin/tar --sort=name --format=gnu \
            --mtime="@$DEV_CHECK_SOURCE_DATE_EPOCH" \
            --owner=0 --group=0 --numeric-owner \
            -cf - contract manifest.tsv packages/*.deb
    ) | /usr/bin/gzip -n >"$part" \
        || die 'polkit candidate archive creation failed'
    archive_size="$(/usr/bin/stat -c '%s' "$part")"
    [ "$archive_size" -gt 0 ] && [ "$archive_size" -le 134217728 ] \
        || die 'polkit candidate archive size is outside its bound'
    archive_sha="$(/usr/bin/sha256sum "$part" | /usr/bin/cut -d' ' -f1)"
    /usr/bin/chmod 0400 -- "$part"
    /usr/bin/mv -T -- "$part" "$candidate" \
        || die 'polkit candidate publication failed'
    /usr/bin/printf 'POLKIT_RUNTIME_CANDIDATE=staged base=%s packages=%s bytes=%s sha256=%s path=%s\n' \
        "$DEV_CHECK_IMAGE_ID" "$package_count" "$archive_size" "$archive_sha" "$candidate"
}

maintenance_stage_pa_runtime_candidate() {
    require_image_pin PA_RUNTIME_PULSEAUDIO_VERSION
    require_image_pin PA_RUNTIME_PULSEAUDIO_SIZE
    require_image_pin PA_RUNTIME_PULSEAUDIO_SHA256
    local output="$ONLINE_FETCH_TMP/pa-runtime-output"
    local parent="$ONLINE_CANDIDATE_ROOT/pa-runtime"
    local part="$parent/.pa-runtime-candidate.tar.gz.part"
    local candidate="$parent/pa-runtime-candidate.tar.gz"
    local archive_size archive_sha package_count
    [ "$PA_RUNTIME_PULSEAUDIO_SIZE" = 1173760 ] \
        && [[ "$PA_RUNTIME_PULSEAUDIO_VERSION" =~ ^[0-9A-Za-z.+:~\-]+$ ]] \
        || die 'PulseAudio package version or size pin differs from signed discovery'
    for directory in "$ONLINE_CANDIDATE_ROOT" "$parent"; do
        if [ ! -e "$directory" ] && [ ! -L "$directory" ]; then
            /usr/bin/install -d -m 0700 -- "$directory"
        fi
        [ -d "$directory" ] && [ ! -L "$directory" ] \
            && [ "$(/usr/bin/stat -c '%u:%g:%a' "$directory")" \
                = "$ONLINE_FETCH_UID:$ONLINE_FETCH_GID:700" ] \
            || die "PulseAudio candidate directory authority differs: $directory"
    done
    [ ! -e "$candidate" ] && [ ! -L "$candidate" ] \
        && [ ! -e "$part" ] && [ ! -L "$part" ] \
        || die 'PulseAudio candidate or staging already exists; inspect it before another acquisition'
    /usr/bin/install -d -m 0700 -- "$output"
    load_image devcheck
    online_docker_run_archive_acquisition \
        --mount "type=bind,source=$SCRIPT_DIR/stage-pa-runtime-candidate.sh,target=/stage-pa-runtime-candidate.sh,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$output,target=/outputs,bind-recursive=disabled" \
        --env "PA_RUNTIME_UID=$ONLINE_FETCH_UID" \
        --env "PA_RUNTIME_GID=$ONLINE_FETCH_GID" \
        --env "PA_DEV_CHECK_IMAGE_ID=$DEV_CHECK_IMAGE_ID" \
        --env "PA_DEBIAN_SNAPSHOT=$DEV_CHECK_DEBIAN_SNAPSHOT" \
        --env "PA_SECURITY_SNAPSHOT=$DEV_CHECK_SECURITY_SNAPSHOT" \
        --env "PA_VERSION=$PA_RUNTIME_PULSEAUDIO_VERSION" \
        --env "PA_SIZE=$PA_RUNTIME_PULSEAUDIO_SIZE" \
        --env "PA_SHA256=$PA_RUNTIME_PULSEAUDIO_SHA256" \
        "$DEV_CHECK_IMAGE_ID" \
        /bin/bash --noprofile --norc /stage-pa-runtime-candidate.sh /outputs \
        || die 'signed PulseAudio package candidate acquisition failed'
    [ -f "$output/manifest.tsv" ] && [ ! -L "$output/manifest.tsv" ] \
        && [ -f "$output/contract" ] && [ ! -L "$output/contract" ] \
        && [ -d "$output/packages" ] && [ ! -L "$output/packages" ] \
        || die 'PulseAudio candidate output inventory differs'
    package_count="$(/usr/bin/find "$output/packages" -maxdepth 1 -type f -name '*.deb' \
        | /usr/bin/wc -l)"
    [ "$package_count" -gt 0 ] && [ "$package_count" -le 64 ] \
        && [ "$package_count" -eq "$(/usr/bin/wc -l < "$output/manifest.tsv")" ] \
        || die 'PulseAudio candidate manifest cardinality differs'
    (
        cd "$output"
        /usr/bin/tar --sort=name --format=gnu \
            --mtime="@$DEV_CHECK_SOURCE_DATE_EPOCH" \
            --owner=0 --group=0 --numeric-owner \
            -cf - contract manifest.tsv packages/*.deb
    ) | /usr/bin/gzip -n >"$part" \
        || die 'PulseAudio candidate archive creation failed'
    archive_size="$(/usr/bin/stat -c '%s' "$part")"
    [ "$archive_size" -gt 0 ] && [ "$archive_size" -le 134217728 ] \
        || die 'PulseAudio candidate archive size is outside its bound'
    archive_sha="$(/usr/bin/sha256sum "$part" | /usr/bin/cut -d' ' -f1)"
    /usr/bin/chmod 0400 -- "$part"
    /usr/bin/mv -T -- "$part" "$candidate" \
        || die 'PulseAudio candidate publication failed'
    /usr/bin/printf 'PA_RUNTIME_CANDIDATE=staged base=%s packages=%s bytes=%s sha256=%s path=%s\n' \
        "$DEV_CHECK_IMAGE_ID" "$package_count" "$archive_size" "$archive_sha" "$candidate"
}

# Networked bootstrap acquisition produces a private, non-authoritative
# candidate archive before its disposable Docker store disappears. Promotion
# to the exact bootstrap name is a separate pin-reviewed operation, and the
# promoted bootstrap still requires the networkless nonroot certification
# transaction before it can become release authority.

online_fetch_builder_runtime_ref() {
    [ "$#" -eq 1 ] || die "online builder runtime selection requires one config ID"
    case "$1" in
        "$DEB_BUILDER_CONFIG_ID") printf '%s\n' "$DEB_BUILDER_IMAGE_ID" ;;
        "$ANDROID_BUILDER_CONFIG_ID") printf '%s\n' "$ANDROID_BUILDER_IMAGE_ID" ;;
        "$WIN_HELPER_CONFIG_ID") printf '%s\n' "$WIN_HELPER_IMAGE_ID" ;;
        *) die "online builder config ID is outside the closed certified set" ;;
    esac
}

cargo_tool_output_tool() {
    /usr/bin/python3 -I -S "$SCRIPT_DIR/online-cargo-tool-output.py" "$@"
}

cargo_tool_output_semantic_args() {
    local kind="$1" tool_version
    case "$kind" in
        frb) tool_version="$FLUTTER_RUST_BRIDGE_VERSION" ;;
        cargo-ndk) tool_version="$CARGO_NDK_VERSION" ;;
        *) die "unsupported networked Cargo tool kind: $kind" ;;
    esac
    printf '%s\0' \
        --kind "$kind" \
        --tool-version "$tool_version" \
        --rust-version "$RUST_VERSION"
}

retire_cargo_tool_output_staging() {
    local staging="$1" staging_id="$2" kind="$3" disposition
    disposition="$(
        cargo_tool_output_tool recover \
            --online "$ONLINE_DIR" --staging "$staging" \
            --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
            --kind "$kind"
    )" || die "cannot reconcile private $kind Cargo tool staging"
    log "$kind Cargo tool staging reconciliation: $disposition"
    /usr/bin/python3 -I -S \
        "$LIB_DIR/restore-private-directory-modes.py" \
        --root "$staging" --expected-identity "$staging_id" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private $kind Cargo tool staging traversal"
    /usr/bin/python3 -I -S \
        "$LIB_DIR/verify-private-tree-closure.py" \
        --remove-private-root "$staging" --expected-identity "$staging_id" \
        || die "cannot retire private $kind Cargo tool staging"
    [ ! -e "$staging" ] && [ ! -L "$staging" ] \
        || die "private $kind Cargo tool staging survived retirement"
}

recover_cargo_tool_output_staging() {
    local kind="$1" stale=() staging staging_id
    mapfile -d '' stale < <(
        /usr/bin/find "$ONLINE_DIR" -mindepth 1 -maxdepth 1 \
            -name ".rustdesk-cargo-tool-$kind.*" -print0
    )
    for staging in "${stale[@]}"; do
        [ -d "$staging" ] && [ ! -L "$staging" ] \
            || die "reserved $kind Cargo tool staging entry is not one real directory: $staging"
        staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
        retire_cargo_tool_output_staging "$staging" "$staging_id" "$kind"
    done
}

stage_cargo_installed_tool() {
    local kind="$1" builder="$2" existing_mode="${3:-reuse}"
    local role package binary tool_version features destination
    case "$kind:$builder" in
        "frb:$DEB_BUILDER_CONFIG_ID")
            role=deb-builder
            package=flutter_rust_bridge_codegen
            binary=flutter_rust_bridge_codegen
            tool_version="$FLUTTER_RUST_BRIDGE_VERSION"
            features=uuid
            destination=frb-tool
            ;;
        "cargo-ndk:$ANDROID_BUILDER_CONFIG_ID")
            role=android-builder
            package=cargo-ndk
            binary=cargo-ndk
            tool_version="$CARGO_NDK_VERSION"
            features=
            destination=cargo-ndk-tool
            ;;
        *) die "networked Cargo tool request is outside the closed producer set" ;;
    esac
    case "$existing_mode" in
        reuse|reproduce) ;;
        *) die "unsupported existing Cargo tool disposition: $existing_mode" ;;
    esac
    local status=0 input_status=0 output_status=0 publication_status=0
    local existing=0 reproduced_sha256= reproduced_size=
    local lock_fd staging staging_id output_id
    local semantic_args=()
    load_image "$role"
    exec {lock_fd}<"$ONLINE_DIR" \
        || die "cannot open the online root for $kind Cargo tool serialization"
    "$FLOCK_BIN" --exclusive --nonblock "$lock_fd" \
        || die "another Cargo tool output transaction already owns the online root"
    verify_sha256 \
        "$ONLINE_DIR/rust-${RUST_VERSION}.tar.xz" "$SHA256_RUST_1_75"
    recover_cargo_tool_output_staging "$kind"
    mapfile -d '' semantic_args < <(cargo_tool_output_semantic_args "$kind")
    if [ -e "$ONLINE_DIR/$destination" ] || [ -L "$ONLINE_DIR/$destination" ]; then
        cargo_tool_output_tool check-complete \
            --online "$ONLINE_DIR" \
            --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
            "${semantic_args[@]}" \
            || die "existing $kind Cargo tool is incomplete or structurally unsafe"
        if [ "$existing_mode" = reuse ]; then
            "$FLOCK_BIN" --unlock "$lock_fd" \
                || die "cannot release the $kind Cargo tool transaction lock"
            exec {lock_fd}<&-
            log "$kind Cargo tool already staged and semantically verified, skipping"
            return 0
        fi
        existing=1
    fi
    staging="$(
        umask 077
        /usr/bin/mktemp -d "$ONLINE_DIR/.rustdesk-cargo-tool-$kind.XXXXXXXXXX"
    )" || die "cannot create same-filesystem private $kind Cargo tool staging"
    staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
    if ! cargo_tool_output_tool prepare \
        --online "$ONLINE_DIR" --staging "$staging" \
        --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
        "${semantic_args[@]}"
    then
        /usr/bin/python3 -I -S \
            "$LIB_DIR/restore-private-directory-modes.py" \
            --root "$staging" --expected-identity "$staging_id" \
            --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
            || die "failed $kind Cargo tool preparation left non-restorable private staging"
        /usr/bin/python3 -I -S \
            "$LIB_DIR/verify-private-tree-closure.py" \
            --remove-private-root "$staging" --expected-identity "$staging_id" \
            || die "failed $kind Cargo tool preparation left non-retirable private staging"
        die "cannot prepare private $kind Cargo tool staging"
    fi
    output_id="$(/usr/bin/stat -c '%d:%i' -- "$staging/output")"
    log "installing pinned $package $tool_version into private checked output; ./online/inputs is read-only"
    online_docker_run \
        --env CARGO_TOOL_PACKAGE="$package" \
        --env CARGO_TOOL_BINARY="$binary" \
        --env CARGO_TOOL_VERSION="$tool_version" \
        --env CARGO_TOOL_FEATURES="$features" \
        --env RUST_VERSION="$RUST_VERSION" \
        --mount "type=bind,source=$ONLINE_DIR,target=/online,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$staging/output,target=/outputs/tool" \
        "$(online_fetch_builder_runtime_ref "$builder")" /bin/bash --noprofile --norc -euo pipefail -c '
            toolchain="/tmp/toolchain"
            archive="/online/rust-${RUST_VERSION}.tar.xz"
            installer="$toolchain/rust-${RUST_VERSION}.0-x86_64-unknown-linux-gnu/install.sh"
            mkdir -p "$toolchain" /tmp/home /tmp/cargo-home /tmp/cargo-target
            tar -C "$toolchain" -xf "$archive"
            "$installer" --prefix=/tmp/rust --disable-ldconfig \
                --components=rustc,cargo,rust-std-x86_64-unknown-linux-gnu >/dev/null
            export HOME=/tmp/home
            export CARGO_HOME=/tmp/cargo-home
            export CARGO_TARGET_DIR=/tmp/cargo-target
            export PATH=/tmp/rust/bin:$PATH
            install_args=(
                cargo install "$CARGO_TOOL_PACKAGE"
                --version "$CARGO_TOOL_VERSION"
                --locked
                --root /outputs/tool
                --bin "$CARGO_TOOL_BINARY"
                --target x86_64-unknown-linux-gnu
                --profile release
            )
            if [ -n "$CARGO_TOOL_FEATURES" ]; then
                install_args+=(--features "$CARGO_TOOL_FEATURES")
            fi
            "${install_args[@]}"
        ' || status=$?
    (
        verify_sha256 \
            "$ONLINE_DIR/rust-${RUST_VERSION}.tar.xz" "$SHA256_RUST_1_75"
    ) || input_status=$?
    /usr/bin/python3 -I -S \
        "$LIB_DIR/restore-private-directory-modes.py" \
        --root "$staging/output" --expected-identity "$output_id" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private $kind Cargo tool output traversal"
    cargo_tool_output_tool verify \
        --online "$ONLINE_DIR" --staging "$staging" \
        --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
        "${semantic_args[@]}" \
        || output_status=$?
    if [ "$status" -eq 0 ] && [ "$input_status" -eq 0 ] && [ "$output_status" -eq 0 ]; then
        if [ "$existing" -eq 1 ]; then
            cargo_tool_output_tool compare-existing \
                --online "$ONLINE_DIR" --staging "$staging" \
                --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
                "${semantic_args[@]}" \
                || publication_status=$?
            if [ "$publication_status" -eq 0 ]; then
                reproduced_sha256="$(/usr/bin/sha256sum \
                    "$ONLINE_DIR/$destination/bin/$binary" | /usr/bin/awk '{ print $1 }')"
                reproduced_size="$(/usr/bin/stat -c %s -- \
                    "$ONLINE_DIR/$destination/bin/$binary")"
            fi
        else
            cargo_tool_output_tool publish \
                --online "$ONLINE_DIR" --staging "$staging" \
                --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
                "${semantic_args[@]}" \
                || publication_status=$?
        fi
    fi
    retire_cargo_tool_output_staging "$staging" "$staging_id" "$kind"
    "$FLOCK_BIN" --unlock "$lock_fd" \
        || die "cannot release the $kind Cargo tool transaction lock"
    exec {lock_fd}<&-
    [ "$input_status" -eq 0 ] || die "networked $kind Cargo tool input postcondition failed"
    [ "$output_status" -eq 0 ] || die "networked $kind Cargo tool output postcondition failed"
    [ "$status" -eq 0 ] || die "networked $kind Cargo tool producer failed"
    [ "$publication_status" -eq 0 ] \
        || die "networked $kind Cargo tool publication/reproduction failed"
    if [ "$existing" -eq 1 ]; then
        log "$kind Cargo tool independently reproduced byte-for-byte: size=$reproduced_size sha256=$reproduced_sha256"
    fi
}

# ── The FRB codegen tool (R-B7): built FOR ubuntu:18.04, staged to ./online/inputs/frb-tool ──
# build_one needs flutter_rust_bridge_codegen to (re)generate the bridge; it cannot
# `cargo install` it offline (its deps are not in the main vendor set), so build it HERE
# (networked) in the deb-builder image with the pinned rust — exactly as upstream's
# bridge.yml does: `cargo install ... --version <pin> --features uuid --locked`.
build_frb_codegen() {
    case "${1:-reuse}" in
        reuse|reproduce) ;;
        *) die "build_frb_codegen accepts only reuse or reproduce" ;;
    esac
    local builder="$DEB_BUILDER_CONFIG_ID"
    stage_cargo_installed_tool frb "$builder" "${1:-reuse}"
}

# ── The flutter pub cache (R-B7): hosted + git deps, staged to ./online/inputs/pub-cache ──
# Pub receives the canonical cache path but only through one nested private output
# mount. The exact pinned Flutter archive and committed source authority remain
# read-only. Both the app and pinned flutter_tools lockfiles are enforced.
pub_cache_output_tool() {
    [ -n "${GRADLE_SOURCE_AUTHORITY:-}" ] \
        || die "Pub-cache output authority requires the exact source snapshot"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/online-pub-cache-output.py" "$@"
}

pub_cache_provenance_args() {
    printf '%s\0' \
        --source-commit "$GRADLE_SOURCE_COMMIT" \
        --source-tree "$GRADLE_SOURCE_TREE" \
        --source-archive-sha256 "$GRADLE_SOURCE_ARCHIVE_SHA256" \
        --flutter-version "$FLUTTER_VERSION" \
        --flutter-archive-sha256 "$SHA256_FLUTTER_LINUX"
}

retire_pub_cache_output_staging() {
    local staging="$1" staging_id="$2" disposition archive
    disposition="$(
        pub_cache_output_tool recover \
            --online "$ONLINE_DIR" --staging "$staging" \
            --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID"
    )" || die "cannot reconcile private Pub-cache output staging"
    log "Pub-cache output staging reconciliation: $disposition"
    if [ "$disposition" = replaced ] || [ "$disposition" = replaced-staged ]; then
        prepare_retired_online_input_root
        archive="$(
            pub_cache_output_tool archive-replaced \
                --online "$ONLINE_DIR" --staging "$staging" \
                --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID"
        )" || die "cannot archive the completed Pub-cache replacement record"
        [ -d "$archive" ] && [ ! -L "$archive" ] \
            || die "Pub-cache replacement-record archive is not one real directory"
        [ ! -e "$staging" ] && [ ! -L "$staging" ] \
            || die "private Pub-cache staging survived archival"
        retire_archived_online_input "$archive" "completed Pub-cache replacement"
        retire_empty_online_input_root
        log "Displaced Pub cache and its completed replacement record were exactly retired"
        return 0
    fi
    case "$disposition" in
        unpublished|published|unselected-while-occupied|replacement-prepared) ;;
        *) die "private Pub-cache output staging has an unknown disposition" ;;
    esac
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/restore-private-directory-modes.py" \
        --root "$staging" --expected-identity "$staging_id" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private Pub-cache output staging traversal"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/verify-private-tree-closure.py" \
        --remove-private-root "$staging" --expected-identity "$staging_id" \
        || die "cannot retire private Pub-cache output staging"
    [ ! -e "$staging" ] && [ ! -L "$staging" ] \
        || die "private Pub-cache output staging survived retirement"
    retire_empty_online_input_root_if_present
}

recover_pub_cache_output_staging() {
    local stale=() staging staging_id
    reconcile_retired_online_input_archives
    mapfile -d '' stale < <(
        /usr/bin/find "$ONLINE_DIR" -mindepth 1 -maxdepth 1 \
            -name '.rustdesk-pub-cache.*' -print0
    )
    for staging in "${stale[@]}"; do
        [ -d "$staging" ] && [ ! -L "$staging" ] \
            || die "reserved Pub-cache output staging entry is not one real directory: $staging"
        staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
        retire_pub_cache_output_staging "$staging" "$staging_id"
    done
}

prepare_pub_cache_output_staging() {
    PUB_CACHE_OUTPUT_STAGING="$(
        umask 077
        /usr/bin/mktemp -d "$ONLINE_DIR/.rustdesk-pub-cache.XXXXXXXXXX"
    )" || die "cannot create same-filesystem private Pub-cache output staging"
    PUB_CACHE_OUTPUT_STAGING_ID="$(
        /usr/bin/stat -c '%d:%i' -- "$PUB_CACHE_OUTPUT_STAGING"
    )"
    readonly PUB_CACHE_OUTPUT_STAGING PUB_CACHE_OUTPUT_STAGING_ID
    if ! pub_cache_output_tool prepare \
        --online "$ONLINE_DIR" --staging "$PUB_CACHE_OUTPUT_STAGING" \
        --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
        "${PUB_CACHE_PROVENANCE_ARGS[@]}"
    then
        /usr/bin/python3 -I -S \
            "$GRADLE_SOURCE_AUTHORITY/scripts/restore-private-directory-modes.py" \
            --root "$PUB_CACHE_OUTPUT_STAGING" \
            --expected-identity "$PUB_CACHE_OUTPUT_STAGING_ID" \
            --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
            || die "failed Pub-cache output preparation left non-restorable private staging"
        /usr/bin/python3 -I -S \
            "$GRADLE_SOURCE_AUTHORITY/scripts/verify-private-tree-closure.py" \
            --remove-private-root "$PUB_CACHE_OUTPUT_STAGING" \
            --expected-identity "$PUB_CACHE_OUTPUT_STAGING_ID" \
            || die "failed Pub-cache output preparation left non-retirable private staging"
        die "cannot prepare private Pub-cache output staging"
    fi
    PUB_CACHE_OUTPUT_ID="$(
        /usr/bin/stat -c '%d:%i' -- "$PUB_CACHE_OUTPUT_STAGING/output"
    )"
    readonly PUB_CACHE_OUTPUT_ID
}

restore_pub_cache_output_traversal() {
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/restore-private-directory-modes.py" \
        --root "$PUB_CACHE_OUTPUT_STAGING/output" \
        --expected-identity "$PUB_CACHE_OUTPUT_ID" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private Pub-cache output traversal"
}

verify_pub_cache_resolution() {
    local cache="$1" builder="$DEB_BUILDER_CONFIG_ID"
    local -a pub_cache_mounts
    [ -d "$cache" ] && [ ! -L "$cache" ] \
        || die "Pub-cache semantic candidate is not one real directory"
    mapfile -d '' pub_cache_mounts < <(pub_cache_mount_args "$cache" /online/pub-cache \
        "$ONLINE_FETCH_UID" "$ONLINE_FETCH_GID")
    online_docker_run_pub_semantic \
        --mount "type=bind,source=$ONLINE_DIR/flutter-${FLUTTER_VERSION}.tar.xz,target=/inputs/flutter.tar.xz,readonly,bind-recursive=disabled" \
        "${pub_cache_mounts[@]}" \
        --mount "type=bind,source=$GRADLE_SOURCE_AUTHORITY,target=/authority,readonly,bind-recursive=disabled" \
        --env "RUSTDESK_FLUTTER_VERSION=$FLUTTER_VERSION" \
        --env "RUSTDESK_FLUTTER_TOOLS_LOCK_SHA256=$SHA256_FLUTTER_TOOLS_LOCK" \
        --workdir /tmp \
        "$(online_fetch_builder_runtime_ref "$builder")" /bin/bash --noprofile --norc -euo pipefail -c '
        umask 077
        mkdir /tmp/toolchain /tmp/home /tmp/project
        tar -C /tmp/toolchain --exclude=flutter/.pub-preload-cache -xf /inputs/flutter.tar.xz
        cp -a /authority/flutter/. /tmp/project/
        chmod -R u+rwX /tmp/project
        export HOME=/tmp/home PUB_CACHE=/online/pub-cache CI=true
        export PUB_HOSTED_URL=https://pub.dev
        export FLUTTER_SUPPRESS_ANALYTICS=true
        export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_OPTIONAL_LOCKS=0
        export PATH=/tmp/toolchain/flutter/bin:/tmp/toolchain/flutter/bin/cache/dart-sdk/bin:/usr/bin:/bin
        authority_lock="$(sha256sum /authority/flutter/pubspec.lock | awk "{print \$1}")"
        tools_lock="$(sha256sum /tmp/toolchain/flutter/packages/flutter_tools/pubspec.lock | awk "{print \$1}")"
        (cd /tmp/toolchain/flutter/packages/flutter_tools \
            && dart pub get --offline --enforce-lockfile >/dev/null)
        [ "$tools_lock" = "$(sha256sum /tmp/toolchain/flutter/packages/flutter_tools/pubspec.lock | awk "{print \$1}")" ]
        /authority/scripts/finalize-flutter-tools-offline.sh \
            /tmp/toolchain/flutter \
            "$RUSTDESK_FLUTTER_VERSION" \
            "$RUSTDESK_FLUTTER_TOOLS_LOCK_SHA256"
        (cd /tmp/project && dart pub get --offline --enforce-lockfile >/dev/null)
        (cd /tmp/project && flutter pub get --offline --enforce-lockfile >/dev/null)
        [ "$authority_lock" = "$(sha256sum /tmp/project/pubspec.lock | awk "{print \$1}")" ]

        git_specs=(
          "dynamic_layouts|24cb88413fa5181d949ddacbb30a65d5c459e7d9|.|https://github.com/rustdesk-org/dynamic_layouts.git"
          "window_size|eb3964990cf19629c89ff8cb4a37640c7b3d5601|plugins/window_size|https://github.com/google/flutter-desktop-embedding.git"
        )
        [ "${#git_specs[@]}" -eq 2 ]
        for spec in "${git_specs[@]}"; do
            IFS="|" read -r package resolved package_path url <<<"$spec"
            checkouts=(/online/pub-cache/git/*-"$resolved")
            [ "${#checkouts[@]}" -eq 1 ] && [ -d "${checkouts[0]}" ]
            checkout="${checkouts[0]}"
            [ "$(cat "$checkout/.git/pub-packages")" = "$package_path" ]
            [ "$(/usr/bin/git -c safe.directory="$checkout" -C "$checkout" rev-parse --verify "HEAD^{commit}")" = "$resolved" ]
            [ -z "$(/usr/bin/git -c safe.directory="$checkout" -C "$checkout" status --porcelain=v1 --untracked-files=all)" ]
            /usr/bin/git -c safe.directory="$checkout" -C "$checkout" diff --no-ext-diff --quiet --
            /usr/bin/git -c safe.directory="$checkout" -C "$checkout" diff --cached --no-ext-diff --quiet --
            remote="$(
                /usr/bin/git -c safe.directory="$checkout" -C "$checkout" \
                    config --path --get remote.origin.url
            )"
            case "$remote" in /online/pub-cache/git/cache/*) ;; *) exit 1 ;; esac
            [ -d "$remote" ] && [ ! -L "$remote" ]
            [ "$(
                /usr/bin/git -c safe.directory="$remote" --git-dir="$remote" \
                    config --get remote.origin.url
            )" = "$url" ]
            /usr/bin/git -c safe.directory="$checkout" -C "$checkout" \
                fsck --full --no-dangling --no-reflogs >/dev/null
            /usr/bin/git -c safe.directory="$remote" --git-dir="$remote" \
                fsck --full --no-dangling --no-reflogs >/dev/null
            /usr/bin/git -c safe.directory="$remote" --git-dir="$remote" \
                cat-file -e "${resolved}^{commit}"
            tree_listing=/tmp/pub-cache-git-tree
            /usr/bin/git -c safe.directory="$checkout" -C "$checkout" \
                ls-tree -rz --full-tree -r HEAD >"$tree_listing"
            bad_mode=""
            while IFS= read -r -d "" entry; do
                mode="${entry%% *}"
                case "$mode" in 100644|100755|120000) ;; *) bad_mode="$mode"; break ;; esac
            done <"$tree_listing"
            rm -f -- "$tree_listing"
            [ -z "$bad_mode" ]
            [ -f "$checkout/$package_path/pubspec.yaml" ]
            grep -qE "^name:[[:space:]]*$package\$" "$checkout/$package_path/pubspec.yaml"
        done
    '
}

produce_pub_cache_candidate() {
    local output="$1" builder="$DEB_BUILDER_CONFIG_ID"
    [ -d "$output" ] && [ ! -L "$output" ] \
        || die "Pub-cache producer output is not one real directory"
    online_docker_run \
        --mount "type=bind,source=$ONLINE_DIR/flutter-${FLUTTER_VERSION}.tar.xz,target=/inputs/flutter.tar.xz,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$output,target=/online/pub-cache" \
        --mount "type=bind,source=$GRADLE_SOURCE_BUILD/flutter,target=/project-source,readonly,bind-recursive=disabled" \
        --workdir /tmp \
        "$(online_fetch_builder_runtime_ref "$builder")" /bin/bash --noprofile --norc -euo pipefail -c '
        umask 077
        mkdir /tmp/toolchain /tmp/home /tmp/project
        tar -C /tmp/toolchain --exclude=flutter/.pub-preload-cache -xf /inputs/flutter.tar.xz
        cp -a /project-source/. /tmp/project/
        chmod -R u+rwX /tmp/project
        export HOME=/tmp/home PUB_CACHE=/online/pub-cache CI=true
        export PUB_HOSTED_URL=https://pub.dev
        export FLUTTER_SUPPRESS_ANALYTICS=true
        export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_OPTIONAL_LOCKS=0
        export PATH=/tmp/toolchain/flutter/bin:/tmp/toolchain/flutter/bin/cache/dart-sdk/bin:/usr/bin:/bin
        project_lock="$(sha256sum /project-source/pubspec.lock | awk "{print \$1}")"
        tools_lock="$(sha256sum /tmp/toolchain/flutter/packages/flutter_tools/pubspec.lock | awk "{print \$1}")"
        (cd /tmp/toolchain/flutter/packages/flutter_tools \
            && dart pub get --enforce-lockfile)
        [ "$tools_lock" = "$(sha256sum /tmp/toolchain/flutter/packages/flutter_tools/pubspec.lock | awk "{print \$1}")" ]
        (cd /tmp/project && flutter pub get --enforce-lockfile)
        [ "$project_lock" = "$(sha256sum /tmp/project/pubspec.lock | awk "{print \$1}")" ]
        rm -rf -- \
            "$PUB_CACHE/active_roots" \
            "$PUB_CACHE/_temp" \
            "$PUB_CACHE/log" \
            "$PUB_CACHE/README.md" \
            "$PUB_CACHE/hosted/pub.dev/.cache"
        while IFS= read -r -d "" checkout; do
            rm -rf -- "$checkout/.git/logs"
            rm -f -- \
                "$checkout/.git/FETCH_HEAD" \
                "$checkout/.git/ORIG_HEAD" \
                "$checkout/.git/COMMIT_EDITMSG" \
                "$checkout/.git/index" \
                "$checkout/.git/index.lock"
            /usr/bin/git -c safe.directory="$checkout" -c index.version=2 \
                -C "$checkout" read-tree HEAD
        done < <(find "$PUB_CACHE/git" -mindepth 1 -maxdepth 1 -type d \
            ! -name cache -print0 | LC_ALL=C sort -z)
        while IFS= read -r -d "" bare; do
            rm -rf -- "$bare/logs"
            rm -f -- "$bare/FETCH_HEAD" "$bare/ORIG_HEAD"
        done < <(find "$PUB_CACHE/git/cache" -mindepth 1 -maxdepth 1 -type d \
            -print0 | LC_ALL=C sort -z)
    '
}

stage_pub_cache() {
    local builder="$DEB_BUILDER_CONFIG_ID"
    local status=0 reproduction_status=0 source_status=0 input_status=0 output_status=0
    local reproduction_output_status=0 semantic_status=0 reproduction_semantic_status=0
    local pin_status=0 publication_status=0
    local lock_fd receipt="" seal_receipt="" digest="" reproduction_receipt="" reproduction_digest=""
    local reproduction="" current=0 replace_existing=0
    load_image deb-builder
    exec {lock_fd}<"$ONLINE_DIR" \
        || die "cannot open the online root for Pub-cache output serialization"
    "$FLOCK_BIN" --exclusive --nonblock "$lock_fd" \
        || die "another Pub-cache output transaction already owns the online root"
    prepare_gradle_source
    verify_sha256 "$ONLINE_DIR/flutter-${FLUTTER_VERSION}.tar.xz" "$SHA256_FLUTTER_LINUX"
    recover_pub_cache_output_staging
    mapfile -d '' PUB_CACHE_PROVENANCE_ARGS < <(pub_cache_provenance_args)
    readonly PUB_CACHE_PROVENANCE_ARGS
    if [ -e "$ONLINE_DIR/pub-cache" ] || [ -L "$ONLINE_DIR/pub-cache" ]; then
        if receipt="$(
            pub_cache_output_tool check-complete \
                --online "$ONLINE_DIR" \
                --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID"
        )" \
           && [[ "$receipt" =~ ^sha256=([0-9a-f]{64})$ ]] \
           && [ "${BASH_REMATCH[1]}" = "$SHA256_PUB_CACHE_CLOSURE_V1" ] \
           && verify_pub_cache_resolution "$ONLINE_DIR/pub-cache"
        then
            current=1
        elif seal_receipt="$(
            pub_cache_output_tool seal-exact-existing \
                --online "$ONLINE_DIR" \
                --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
                --expected-digest "$SHA256_PUB_CACHE_CLOSURE_V1"
        )" \
           && [[ "$seal_receipt" =~ ^sha256=([0-9a-f]{64})$ ]] \
           && [ "${BASH_REMATCH[1]}" = "$SHA256_PUB_CACHE_CLOSURE_V1" ] \
           && receipt="$(
               pub_cache_output_tool check-complete \
                   --online "$ONLINE_DIR" \
                   --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID"
           )" \
           && [[ "$receipt" =~ ^sha256=([0-9a-f]{64})$ ]] \
           && [ "${BASH_REMATCH[1]}" = "$SHA256_PUB_CACHE_CLOSURE_V1" ] \
           && verify_pub_cache_resolution "$ONLINE_DIR/pub-cache"
        then
            current=1
            log "Exact pinned Pub cache root finality was recovered without replacing its closure"
        else
            replace_existing=1
            log "existing Pub cache is stale, unpinned, or semantically incomplete; preparing one verified replacement"
        fi
    fi
    if [ "$current" -eq 0 ]; then
        prepare_pub_cache_output_staging
        log "staging both enforced Pub lock closures into one private output; ./online/inputs remains read-only"
        produce_pub_cache_candidate "$PUB_CACHE_OUTPUT_STAGING/output" || status=$?
        if [ "$status" -eq 0 ]; then
            reproduction="$ONLINE_FETCH_TMP/pub-cache-reproduction"
            [ ! -e "$reproduction" ] && [ ! -L "$reproduction" ] \
                || die "private Pub-cache reproduction root already exists"
            /usr/bin/install -d -m 0700 "$reproduction" \
                || die "cannot create private Pub-cache reproduction root"
            log "independently reproducing the cold Pub closure before publication"
            produce_pub_cache_candidate "$reproduction" || reproduction_status=$?
        fi
    fi
    (verify_gradle_source_unchanged) || source_status=$?
    retire_gradle_source_build
    verify_sha256 "$ONLINE_DIR/flutter-${FLUTTER_VERSION}.tar.xz" "$SHA256_FLUTTER_LINUX" \
        || input_status=$?
    if [ "$current" -eq 0 ]; then
        restore_pub_cache_output_traversal
        receipt="$(
            pub_cache_output_tool verify \
                --online "$ONLINE_DIR" --staging "$PUB_CACHE_OUTPUT_STAGING" \
                --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
                "${PUB_CACHE_PROVENANCE_ARGS[@]}"
        )" || output_status=$?
        if [[ "$receipt" =~ ^sha256=([0-9a-f]{64})$ ]]; then
            digest="${BASH_REMATCH[1]}"
        else
            output_status=1
        fi
        if [ "$status" -eq 0 ] && [ "$reproduction_status" -eq 0 ] \
           && [ "$source_status" -eq 0 ] && [ "$input_status" -eq 0 ] \
           && [ "$output_status" -eq 0 ]; then
            reproduction_receipt="$(
                pub_cache_output_tool verify-reproduction \
                    --cache "$reproduction" \
                    --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID"
            )" || reproduction_output_status=$?
            if [[ "$reproduction_receipt" =~ ^sha256=([0-9a-f]{64})$ ]]; then
                reproduction_digest="${BASH_REMATCH[1]}"
            else
                reproduction_output_status=1
            fi
            if [ "$reproduction_output_status" -eq 0 ] \
               && [ "$reproduction_digest" != "$digest" ]; then
                if ! pub_cache_output_tool compare-reproductions \
                    --first-cache "$PUB_CACHE_OUTPUT_STAGING/output" \
                    --second-cache "$reproduction" \
                    --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID"
                then
                    : # The bounded diagnostic is emitted by the trusted helper.
                fi
                log "independent Pub-cache reproductions differ: first=$digest second=$reproduction_digest"
                reproduction_output_status=1
            fi
        fi
        if [ "$status" -eq 0 ] && [ "$source_status" -eq 0 ] \
           && [ "$input_status" -eq 0 ] && [ "$output_status" -eq 0 ]; then
            verify_pub_cache_resolution "$PUB_CACHE_OUTPUT_STAGING/output" \
                || semantic_status=$?
        fi
        if [ "$status" -eq 0 ] && [ "$reproduction_status" -eq 0 ] \
           && [ "$source_status" -eq 0 ] && [ "$input_status" -eq 0 ] \
           && [ "$output_status" -eq 0 ] && [ "$reproduction_output_status" -eq 0 ] \
           && [ "$semantic_status" -eq 0 ]; then
            verify_pub_cache_resolution "$reproduction" \
                || reproduction_semantic_status=$?
        fi
        if [ "$status" -eq 0 ] && [ "$reproduction_status" -eq 0 ] \
           && [ "$source_status" -eq 0 ] && [ "$input_status" -eq 0 ] \
           && [ "$output_status" -eq 0 ] && [ "$reproduction_output_status" -eq 0 ] \
           && [ "$semantic_status" -eq 0 ] && [ "$reproduction_semantic_status" -eq 0 ] \
           && [ "$digest" != "$SHA256_PUB_CACHE_CLOSURE_V1" ]; then
            log "reproduced Pub-cache closure differs from its committed pin: sha256=$digest"
            pin_status=1
        fi
        if [ "$status" -eq 0 ] && [ "$source_status" -eq 0 ] \
           && [ "$input_status" -eq 0 ] && [ "$output_status" -eq 0 ] \
           && [ "$reproduction_status" -eq 0 ] \
           && [ "$reproduction_output_status" -eq 0 ] \
           && [ "$semantic_status" -eq 0 ] \
           && [ "$reproduction_semantic_status" -eq 0 ] \
           && [ "$pin_status" -eq 0 ]; then
            if [ "$replace_existing" -eq 1 ]; then
                prepare_retired_online_input_root
                pub_cache_output_tool replace \
                    --online "$ONLINE_DIR" --staging "$PUB_CACHE_OUTPUT_STAGING" \
                    --retired-root "$RETIRED_ONLINE_INPUT_ROOT" \
                    --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
                    "${PUB_CACHE_PROVENANCE_ARGS[@]}" \
                    --expected-digest "$digest" \
                    || publication_status=$?
            else
                pub_cache_output_tool publish \
                    --online "$ONLINE_DIR" --staging "$PUB_CACHE_OUTPUT_STAGING" \
                    --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
                    "${PUB_CACHE_PROVENANCE_ARGS[@]}" \
                    --expected-digest "$digest" \
                    || publication_status=$?
            fi
        fi
        retire_pub_cache_output_staging \
            "$PUB_CACHE_OUTPUT_STAGING" "$PUB_CACHE_OUTPUT_STAGING_ID"
    fi
    "$FLOCK_BIN" --unlock "$lock_fd" \
        || die "cannot release the Pub-cache output transaction lock"
    exec {lock_fd}<&-
    [ "$source_status" -eq 0 ] || die "networked Pub-cache source postcondition failed"
    [ "$input_status" -eq 0 ] || die "networked Pub-cache Flutter-input postcondition failed"
    [ "$output_status" -eq 0 ] || die "networked Pub-cache output postcondition failed"
    [ "$status" -eq 0 ] || die "networked Pub-cache producer failed"
    [ "$reproduction_status" -eq 0 ] || die "independent Pub-cache producer failed"
    [ "$reproduction_output_status" -eq 0 ] || die "independent Pub-cache output differs"
    [ "$semantic_status" -eq 0 ] || die "networkless Pub-cache semantic replay failed"
    [ "$reproduction_semantic_status" -eq 0 ] \
        || die "independent networkless Pub-cache semantic replay failed"
    [ "$pin_status" -eq 0 ] || die "reproduced Pub-cache closure is not the committed closure"
    [ "$publication_status" -eq 0 ] || die "networked Pub-cache output publication failed"
    log "Pub cache is cold-reproduced, structurally closed, pin-bound, and both enforced lockfiles resolve offline"
}

# ── vcpkg overlay distfiles (R-B12(a)) ─────────────────────────────────────────
# libsodium, libvpx and opus come from pinned release archives; the overlay ports accept only these
# captures, and carry their own patches.
stage_libvpx_distfiles() {
    stage_vcpkg_fixed_archives
    require_vcpkg_port_archives
    log "native port sources and Windows build tools are exact"
}

# googlesource builds a different archive of the same commit on every request, so its URL cannot be
# pinned. Instead, the pinned commit is captured with `git archive --format=tar | gzip -n` and checked
# against its SHA512. The bytes depend on the git version in the builder image (2.17.1): re-pin if
# that changes. The libyuv port accepts only this capture, on every platform, so it must exist before
# any native library is built.
libyuv_distfile_output_tool() {
    /usr/bin/python3 -I -S "$SCRIPT_DIR/online-libyuv-distfile-output.py" "$@"
}

libyuv_distfile_output_args() {
    printf '%s\0' \
        --uid "$ONLINE_FETCH_UID" \
        --gid "$ONLINE_FETCH_GID" \
        --commit "$LIBYUV_COMMIT" \
        --sha512 "$SHA512_LIBYUV"
}

retire_libyuv_distfile_staging() {
    local staging="$1" staging_id="$2" disposition
    local output_args=()
    mapfile -d '' output_args < <(libyuv_distfile_output_args)
    disposition="$(
        libyuv_distfile_output_tool recover \
            --online "$ONLINE_DIR" --staging "$staging" \
            "${output_args[@]}"
    )" || die "cannot reconcile private libyuv distfile staging"
    log "libyuv distfile staging reconciliation: $disposition"
    /usr/bin/python3 -I -S \
        "$LIB_DIR/restore-private-directory-modes.py" \
        --root "$staging" --expected-identity "$staging_id" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private libyuv distfile staging traversal"
    /usr/bin/python3 -I -S \
        "$LIB_DIR/verify-private-tree-closure.py" \
        --remove-private-root "$staging" --expected-identity "$staging_id" \
        || die "cannot retire private libyuv distfile staging"
    [ ! -e "$staging" ] && [ ! -L "$staging" ] \
        || die "private libyuv distfile staging survived retirement"
}

recover_libyuv_distfile_staging() {
    local stale=() staging staging_id
    mapfile -d '' stale < <(
        /usr/bin/find "$ONLINE_DIR" -mindepth 1 -maxdepth 1 \
            -name ".rustdesk-libyuv-distfile.*" -print0
    )
    for staging in "${stale[@]}"; do
        [ -d "$staging" ] && [ ! -L "$staging" ] \
            || die "reserved libyuv distfile staging entry is not one real directory: $staging"
        staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
        retire_libyuv_distfile_staging "$staging" "$staging_id"
    done
}

stage_vcpkg_distfiles() {
    stage_libvpx_distfiles
    local builder="$DEB_BUILDER_CONFIG_ID"
    local status=0 output_status=0 publication_status=0
    local lock_fd staging staging_id
    local output_args=()
    load_image deb-builder
    case "$SHA512_LIBYUV" in
        *"${SHA_PENDING}"*) die "libyuv distfile SHA512 is the R-B12 sentinel — record it in pins.env first" ;;
    esac
    mapfile -d '' output_args < <(libyuv_distfile_output_args)
    exec {lock_fd}<"$ONLINE_DIR" \
        || die "cannot open the online root for libyuv distfile serialization"
    "$FLOCK_BIN" --exclusive --nonblock "$lock_fd" \
        || die "another libyuv distfile output transaction already owns the online root"
    recover_libyuv_distfile_staging
    if [ -e "$ONLINE_DIR/libyuv-${LIBYUV_COMMIT}.tar.gz" ] \
       || [ -L "$ONLINE_DIR/libyuv-${LIBYUV_COMMIT}.tar.gz" ]; then
        libyuv_distfile_output_tool check-complete \
            --online "$ONLINE_DIR" "${output_args[@]}" \
            || die "existing libyuv distfile is incomplete or structurally unsafe"
        "$FLOCK_BIN" --unlock "$lock_fd" \
            || die "cannot release the libyuv distfile transaction lock"
        exec {lock_fd}<&-
        log "vcpkg distfile (libyuv) already captured and structurally verified"
        return 0
    fi
    staging="$(
        umask 077
        /usr/bin/mktemp -d "$ONLINE_DIR/.rustdesk-libyuv-distfile.XXXXXXXXXX"
    )" || die "cannot create same-filesystem private libyuv distfile staging"
    staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
    if ! libyuv_distfile_output_tool prepare \
        --online "$ONLINE_DIR" --staging "$staging" \
        "${output_args[@]}"
    then
        /usr/bin/python3 -I -S \
            "$LIB_DIR/restore-private-directory-modes.py" \
            --root "$staging" --expected-identity "$staging_id" \
            --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
            || die "failed libyuv preparation left non-restorable private staging"
        /usr/bin/python3 -I -S \
            "$LIB_DIR/verify-private-tree-closure.py" \
            --remove-private-root "$staging" --expected-identity "$staging_id" \
            || die "failed libyuv preparation left non-retirable private staging"
        die "cannot prepare private libyuv distfile staging"
    fi
    log "capturing the pinned libyuv Git tree into one private checked output"
    online_docker_run \
        --env LIBYUV_COMMIT="$LIBYUV_COMMIT" \
        --env SHA512_LIBYUV="$SHA512_LIBYUV" \
        --mount "type=bind,source=$staging/output,target=/outputs/libyuv.tar.gz" \
        "$(online_fetch_builder_runtime_ref "$builder")" /bin/bash --noprofile --norc -euo pipefail -c '
            export HOME=/tmp/home
            export GIT_CONFIG_NOSYSTEM=1
            export GIT_CONFIG_GLOBAL=/dev/null
            export GIT_ATTR_NOSYSTEM=1
            export GIT_NO_REPLACE_OBJECTS=1
            mkdir -p "$HOME" /tmp/src
            cd /tmp/src
            git init -q
            git remote add origin https://chromium.googlesource.com/libyuv/libyuv
            if ! git -c core.hooksPath=/dev/null -c core.attributesFile=/dev/null \
                fetch -q --depth 1 origin "$LIBYUV_COMMIT"
            then
                cd /tmp
                rm -rf /tmp/src
                git -c core.hooksPath=/dev/null -c core.attributesFile=/dev/null \
                    clone -q --no-checkout \
                    https://chromium.googlesource.com/libyuv/libyuv /tmp/src
                cd /tmp/src
            fi
            git cat-file -e "${LIBYUV_COMMIT}^{commit}"
            git -c core.autocrlf=false -c core.hooksPath=/dev/null \
                -c core.attributesFile=/dev/null \
                archive --format=tar "$LIBYUV_COMMIT" \
                | gzip -n > /outputs/libyuv.tar.gz
            got="$(sha512sum /outputs/libyuv.tar.gz | cut -d" " -f1)"
            [ "$got" = "$SHA512_LIBYUV" ] || {
                echo "R-B12(a) libyuv SHA512 mismatch: got $got want $SHA512_LIBYUV" >&2
                exit 1
            }
        ' || status=$?
    libyuv_distfile_output_tool verify \
        --online "$ONLINE_DIR" --staging "$staging" \
        "${output_args[@]}" \
        || output_status=$?
    if [ "$status" -eq 0 ] && [ "$output_status" -eq 0 ]; then
        libyuv_distfile_output_tool publish \
            --online "$ONLINE_DIR" --staging "$staging" \
            "${output_args[@]}" \
            || publication_status=$?
    fi
    retire_libyuv_distfile_staging "$staging" "$staging_id"
    "$FLOCK_BIN" --unlock "$lock_fd" \
        || die "cannot release the libyuv distfile transaction lock"
    exec {lock_fd}<&-
    [ "$output_status" -eq 0 ] || die "networked libyuv distfile output postcondition failed"
    [ "$status" -eq 0 ] || die "networked libyuv distfile producer failed"
    [ "$publication_status" -eq 0 ] || die "networked libyuv distfile publication failed"
    log "vcpkg distfile captured (libyuv, SHA512-verified and checked-published)"
}

# ── The Android NDK r28c, extracted for the cargo-ndk JNI cross-compile ─────────
# The archive is one immutable read-only input. Its checked extractor receives one
# fresh private output root and no online namespace or final-name authority.
android_ndk_output_tool() {
    /usr/bin/python3 -I -S "$SCRIPT_DIR/online-android-ndk-output.py" "$@"
}

android_ndk_output_args() {
    local builder="$1"
    printf '%s\0' \
        --archive "$ONLINE_DIR/android-ndk-${ANDROID_NDK_VERSION}.zip" \
        --uid "$ONLINE_FETCH_UID" \
        --gid "$ONLINE_FETCH_GID" \
        --version "$ANDROID_NDK_VERSION" \
        --sha256 "$SHA256_ANDROID_NDK_R28C" \
        --builder "$builder"
}

retire_android_ndk_output_staging() {
    local staging="$1" staging_id="$2" builder="$3" disposition
    local output_args=()
    mapfile -d '' output_args < <(android_ndk_output_args "$builder")
    disposition="$(
        android_ndk_output_tool recover \
            --online "$ONLINE_DIR" --staging "$staging" \
            "${output_args[@]}"
    )" || die "cannot reconcile private Android NDK staging"
    log "Android NDK staging reconciliation: $disposition"
    /usr/bin/python3 -I -S \
        "$LIB_DIR/restore-private-directory-modes.py" \
        --root "$staging" --expected-identity "$staging_id" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private Android NDK staging traversal"
    /usr/bin/python3 -I -S \
        "$LIB_DIR/verify-private-tree-closure.py" \
        --remove-private-root "$staging" --expected-identity "$staging_id" \
        || die "cannot retire private Android NDK staging"
    [ ! -e "$staging" ] && [ ! -L "$staging" ] \
        || die "private Android NDK staging survived retirement"
}

recover_android_ndk_output_staging() {
    local builder="$1"
    local stale=() staging staging_id
    mapfile -d '' stale < <(
        /usr/bin/find "$ONLINE_DIR" -mindepth 1 -maxdepth 1 \
            -name ".rustdesk-android-ndk.*" -print0
    )
    for staging in "${stale[@]}"; do
        [ -d "$staging" ] && [ ! -L "$staging" ] \
            || die "reserved Android NDK staging entry is not one real directory: $staging"
        staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
        retire_android_ndk_output_staging \
            "$staging" "$staging_id" "$builder"
    done
}

stage_android_ndk() {
    local builder="$ANDROID_BUILDER_CONFIG_ID"
    local status=0 output_status=0 publication_status=0
    local lock_fd staging staging_id
    local output_args=()
    local archive="$ONLINE_DIR/android-ndk-${ANDROID_NDK_VERSION}.zip"
    load_image android-builder
    verify_sha256 "$archive" "$SHA256_ANDROID_NDK_R28C"
    mapfile -d '' output_args < <(android_ndk_output_args "$builder")
    exec {lock_fd}<"$ONLINE_DIR" \
        || die "cannot open the online root for Android NDK serialization"
    "$FLOCK_BIN" --exclusive --nonblock "$lock_fd" \
        || die "another Android NDK output transaction already owns the online root"
    recover_android_ndk_output_staging "$builder"
    if [ -e "$ONLINE_DIR/android-ndk" ] || [ -L "$ONLINE_DIR/android-ndk" ]; then
        android_ndk_output_tool check-complete \
            --online "$ONLINE_DIR" "${output_args[@]}" \
            || die "existing Android NDK output is incomplete, stale, or unsafe"
        "$FLOCK_BIN" --unlock "$lock_fd" \
            || die "cannot release the Android NDK output transaction lock"
        exec {lock_fd}<&-
        log "Android NDK already staged and exactly archive-verified"
        return 0
    fi
    staging="$(
        umask 077
        /usr/bin/mktemp -d "$ONLINE_DIR/.rustdesk-android-ndk.XXXXXXXXXX"
    )" || die "cannot create same-filesystem private Android NDK staging"
    staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
    if ! android_ndk_output_tool prepare \
        --online "$ONLINE_DIR" --staging "$staging" \
        "${output_args[@]}"
    then
        /usr/bin/python3 -I -S \
            "$LIB_DIR/restore-private-directory-modes.py" \
            --root "$staging" --expected-identity "$staging_id" \
            --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
            || die "failed Android NDK preparation left non-restorable private staging"
        /usr/bin/python3 -I -S \
            "$LIB_DIR/verify-private-tree-closure.py" \
            --remove-private-root "$staging" --expected-identity "$staging_id" \
            || die "failed Android NDK preparation left non-retirable private staging"
        die "cannot prepare private Android NDK staging"
    fi
    log "extracting exact Android NDK ${ANDROID_NDK_VERSION} into private checked output"
    online_docker_run_offline \
        --mount "type=bind,source=$archive,target=/inputs/android-ndk.zip,readonly" \
        --mount "type=bind,source=$SCRIPT_DIR/online-android-ndk-output.py,target=/authority/online-android-ndk-output.py,readonly" \
        --mount "type=bind,source=$staging/output,target=/outputs/android-ndk" \
        "$(online_fetch_builder_runtime_ref "$builder")" \
        /usr/bin/python3 -I -S \
        /authority/online-android-ndk-output.py extract \
        --archive /inputs/android-ndk.zip \
        --output /outputs/android-ndk \
        --version "$ANDROID_NDK_VERSION" \
        --sha256 "$SHA256_ANDROID_NDK_R28C" \
        || status=$?
    if [ ! -f "$archive" ] || [ -L "$archive" ] || \
       [ "$(/usr/bin/sha256sum -- "$archive" | /usr/bin/awk '{print $1}')" != \
         "$SHA256_ANDROID_NDK_R28C" ]
    then
        echo "[FATAL] Android NDK archive changed during extraction" >&2
        output_status=1
    fi
    android_ndk_output_tool verify \
        --online "$ONLINE_DIR" --staging "$staging" \
        "${output_args[@]}" \
        || output_status=$?
    if [ "$status" -eq 0 ] && [ "$output_status" -eq 0 ]; then
        android_ndk_output_tool publish \
            --online "$ONLINE_DIR" --staging "$staging" \
            "${output_args[@]}" \
            || publication_status=$?
    fi
    retire_android_ndk_output_staging \
        "$staging" "$staging_id" "$builder"
    "$FLOCK_BIN" --unlock "$lock_fd" \
        || die "cannot release the Android NDK output transaction lock"
    exec {lock_fd}<&-
    [ "$output_status" -eq 0 ] || die "Android NDK output postcondition failed"
    [ "$status" -eq 0 ] || die "Android NDK extractor failed"
    [ "$publication_status" -eq 0 ] || die "Android NDK publication failed"
    log "Android NDK checked and published without broad online write authority"
}

# ── cargo-ndk (R-B7): the JNI cross-compile orchestrator, staged ───────────────────
# `scripts/fast check android` runs it to type-check the library for Android;
# cargo-ndk is NOT in the main cargo-vendor set, so `cargo install` it HERE (networked) in
# the android-builder image with the pinned rust — exactly as upstream's android job does
# (`cargo install cargo-ndk --version <pin> --locked`). A host-target tool → ./online/inputs/cargo-ndk-tool.
stage_cargo_ndk() {
    local builder="$ANDROID_BUILDER_CONFIG_ID"
    stage_cargo_installed_tool cargo-ndk "$builder"
}

# ── The exact Android SDK archive closure ──────────────────────────────────────
# SDK package aliases are repository-resolution inputs, not content pins. Fetch seven
# exact Google archive names under independently recorded hashes, combine them with
# the already pinned command-line-tools archive, validate every ZIP member and output
# byte, then publish one sealed tree. The producer receives only two read-only files
# and two fresh private writable directories; it never sees online, the repository,
# Docker, a final name, or any host namespace/device/port.
android_sdk_output_tool() {
    /usr/bin/python3 -I -S "$SCRIPT_DIR/online-android-sdk-output.py" "$@"
}

android_sdk_output_args() {
    local builder="$1"
    printf '%s\0' \
        --cmdline-archive "$ONLINE_DIR/android-cmdline-tools.zip" \
        --uid "$ONLINE_FETCH_UID" \
        --gid "$ONLINE_FETCH_GID" \
        --builder "$builder" \
        --package-pin "cmdline-tools=$SHA256_ANDROID_CMDLINE_TOOLS" \
        --package-pin "platform-tools=$SHA256_ANDROID_PLATFORM_TOOLS_37_0_1" \
        --package-pin "build-tools-35.0.0=$SHA256_ANDROID_BUILD_TOOLS_35_0_0" \
        --package-pin "platform-31=$SHA256_ANDROID_PLATFORM_31" \
        --package-pin "platform-33=$SHA256_ANDROID_PLATFORM_33" \
        --package-pin "platform-34=$SHA256_ANDROID_PLATFORM_34" \
        --package-pin "platform-36=$SHA256_ANDROID_PLATFORM_36"
}

retire_android_sdk_output_staging() {
    local staging="$1" staging_id="$2" builder="$3" disposition
    local output_args=()
    mapfile -d '' output_args < <(android_sdk_output_args "$builder")
    disposition="$(
        android_sdk_output_tool recover \
            --online "$ONLINE_DIR" --staging "$staging" \
            "${output_args[@]}"
    )" || die "cannot reconcile private Android SDK staging"
    log "Android SDK staging reconciliation: $disposition"
    /usr/bin/python3 -I -S \
        "$LIB_DIR/restore-private-directory-modes.py" \
        --root "$staging" --expected-identity "$staging_id" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private Android SDK staging traversal"
    /usr/bin/python3 -I -S \
        "$LIB_DIR/verify-private-tree-closure.py" \
        --remove-private-root "$staging" --expected-identity "$staging_id" \
        || die "cannot retire private Android SDK staging"
    [ ! -e "$staging" ] && [ ! -L "$staging" ] \
        || die "private Android SDK staging survived retirement"
}

recover_android_sdk_output_staging() {
    local builder="$1"
    local stale=() staging staging_id
    mapfile -d '' stale < <(
        /usr/bin/find "$ONLINE_DIR" -mindepth 1 -maxdepth 1 \
            -name ".rustdesk-android-sdk.*" -print0
    )
    for staging in "${stale[@]}"; do
        [ -d "$staging" ] && [ ! -L "$staging" ] \
            || die "reserved Android SDK staging entry is not one real directory: $staging"
        staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
        retire_android_sdk_output_staging \
            "$staging" "$staging_id" "$builder"
    done
}

stage_android_sdk() {
    local builder="$ANDROID_BUILDER_CONFIG_ID"
    local status=0 output_status=0 publication_status=0
    local lock_fd staging staging_id
    local output_args=() container_pins=()
    local cmdline_archive="$ONLINE_DIR/android-cmdline-tools.zip"
    load_image android-builder
    [ -f "$cmdline_archive" ] && [ ! -L "$cmdline_archive" ] \
        || die "Android command-line-tools archive is absent or unsafe"
    verify_sha256 "$cmdline_archive" "$SHA256_ANDROID_CMDLINE_TOOLS"
    mapfile -d '' output_args < <(android_sdk_output_args "$builder")
    container_pins=(
        --package-pin "cmdline-tools=$SHA256_ANDROID_CMDLINE_TOOLS"
        --package-pin "platform-tools=$SHA256_ANDROID_PLATFORM_TOOLS_37_0_1"
        --package-pin "build-tools-35.0.0=$SHA256_ANDROID_BUILD_TOOLS_35_0_0"
        --package-pin "platform-31=$SHA256_ANDROID_PLATFORM_31"
        --package-pin "platform-33=$SHA256_ANDROID_PLATFORM_33"
        --package-pin "platform-34=$SHA256_ANDROID_PLATFORM_34"
        --package-pin "platform-36=$SHA256_ANDROID_PLATFORM_36"
    )
    exec {lock_fd}<"$ONLINE_DIR" \
        || die "cannot open the online root for Android SDK serialization"
    "$FLOCK_BIN" --exclusive --nonblock "$lock_fd" \
        || die "another Android SDK transaction already owns the online root"
    recover_android_sdk_output_staging "$builder"
    if [ -e "$ONLINE_DIR/android-sdk" ] || [ -L "$ONLINE_DIR/android-sdk" ]; then
        android_sdk_output_tool check-complete \
            --online "$ONLINE_DIR" "${output_args[@]}" \
            || die "existing Android SDK is incomplete, stale, or structurally unsafe; retire it explicitly before reacquisition"
        "$FLOCK_BIN" --unlock "$lock_fd" \
            || die "cannot release the Android SDK transaction lock"
        exec {lock_fd}<&-
        log "Android SDK already staged and exact-closure verified"
        return 0
    fi
    staging="$(
        umask 077
        /usr/bin/mktemp -d "$ONLINE_DIR/.rustdesk-android-sdk.XXXXXXXXXX"
    )" || die "cannot create same-filesystem private Android SDK staging"
    staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
    if ! android_sdk_output_tool prepare \
        --online "$ONLINE_DIR" --staging "$staging" \
        "${output_args[@]}"
    then
        /usr/bin/python3 -I -S \
            "$LIB_DIR/restore-private-directory-modes.py" \
            --root "$staging" --expected-identity "$staging_id" \
            --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
            || die "failed Android SDK preparation left non-restorable staging"
        /usr/bin/python3 -I -S \
            "$LIB_DIR/verify-private-tree-closure.py" \
            --remove-private-root "$staging" --expected-identity "$staging_id" \
            || die "failed Android SDK preparation left non-retirable staging"
        die "cannot prepare private Android SDK staging"
    fi
    log "acquiring and composing the exact Android SDK archive closure"
    online_docker_run_archive_acquisition \
        --mount "type=bind,source=$cmdline_archive,target=/inputs/android-cmdline-tools.zip,readonly" \
        --mount "type=bind,source=$SCRIPT_DIR/online-android-sdk-output.py,target=/authority/online-android-sdk-output.py,readonly" \
        --mount "type=bind,source=$staging/downloads,target=/outputs/downloads" \
        --mount "type=bind,source=$staging/output,target=/outputs/sdk" \
        "$(online_fetch_builder_runtime_ref "$builder")" \
        /usr/bin/python3 -I -S \
        /authority/online-android-sdk-output.py acquire \
        --cmdline-archive /inputs/android-cmdline-tools.zip \
        --downloads /outputs/downloads \
        --output /outputs/sdk \
        "${container_pins[@]}" \
        || status=$?
    if [ ! -f "$cmdline_archive" ] || [ -L "$cmdline_archive" ] || \
       [ "$(/usr/bin/sha256sum -- "$cmdline_archive" | /usr/bin/awk '{print $1}')" != \
         "$SHA256_ANDROID_CMDLINE_TOOLS" ]
    then
        echo "[FATAL] Android command-line-tools archive changed during acquisition" >&2
        output_status=1
    fi
    android_sdk_output_tool verify \
        --online "$ONLINE_DIR" --staging "$staging" \
        "${output_args[@]}" \
        || output_status=$?
    if [ "$status" -eq 0 ] && [ "$output_status" -eq 0 ]; then
        android_sdk_output_tool publish \
            --online "$ONLINE_DIR" --staging "$staging" \
            "${output_args[@]}" \
            || publication_status=$?
    fi
    retire_android_sdk_output_staging \
        "$staging" "$staging_id" "$builder"
    "$FLOCK_BIN" --unlock "$lock_fd" \
        || die "cannot release the Android SDK transaction lock"
    exec {lock_fd}<&-
    [ "$output_status" -eq 0 ] || die "Android SDK output postcondition failed"
    [ "$status" -eq 0 ] || die "Android SDK acquisition failed"
    [ "$publication_status" -eq 0 ] || die "Android SDK publication failed"
    log "Android SDK checked, sealed, and published without broad online authority"
}

# ── The exact source for a run of Gradle ──
# Only --maintenance-discover-gradle-dependencies runs Gradle with a network, to learn which files a new version needs.
# It works on a private copy of the commit and of the Android SDK. The files for the build itself come from
# scripts/fetch-android-inputs.
prepare_gradle_source() {
    local archive_attribute_status=0 invalid_tree_entry current
    if [ -n "${GRADLE_SOURCE_AUTHORITY:-}" ]; then
        [ -d "$GRADLE_SOURCE_AUTHORITY" ] && [ ! -L "$GRADLE_SOURCE_AUTHORITY" ] \
            || die "retained exact source authority changed before reuse"
        [ -f "$GRADLE_SOURCE_ARCHIVE" ] && [ ! -L "$GRADLE_SOURCE_ARCHIVE" ] \
            || die "retained exact source archive changed before reuse"
        current="$(online_source_git rev-parse --verify 'HEAD^{commit}')" \
            || die "cannot re-resolve the exact Gradle-warm source commit"
        [ "$current" = "$GRADLE_SOURCE_COMMIT" ] \
            || die "the live source commit changed before exact-source reuse"
        current="$(online_source_git rev-parse --verify "${GRADLE_SOURCE_COMMIT}^{tree}")" \
            || die "cannot re-resolve the exact Gradle-warm source tree"
        [ "$current" = "$GRADLE_SOURCE_TREE" ] \
            || die "the live source tree changed before exact-source reuse"
        verify_clean_live_checkout_state "before exact-source reuse" \
            || die "exact-source reuse requires one clean canonical committed source tree"
        [ "$(/usr/bin/sha256sum "$GRADLE_SOURCE_ARCHIVE" | /usr/bin/awk '{print $1}')" \
           = "$GRADLE_SOURCE_ARCHIVE_SHA256" ] \
            || die "retained exact source archive changed before reuse"
        GRADLE_SOURCE_BUILD="$ONLINE_FETCH_TMP/gradle-source-build"
        [ ! -e "$GRADLE_SOURCE_BUILD" ] && [ ! -L "$GRADLE_SOURCE_BUILD" ] \
            || die "exact writable source path was not retired before reuse"
        /usr/bin/install -d -m 0700 "$GRADLE_SOURCE_BUILD"
        "$TAR_BIN" --extract --file="$GRADLE_SOURCE_ARCHIVE" \
            --directory="$GRADLE_SOURCE_BUILD" --no-same-owner --no-same-permissions \
            || die "cannot recreate the exact writable source"
        invalid_tree_entry="$(/usr/bin/find "$GRADLE_SOURCE_BUILD" \
            \( -type l -o \( ! -type d -a ! -type f \) \) -print -quit)" \
            || die "cannot inspect the recreated exact source"
        [ -z "$invalid_tree_entry" ] \
            || die "recreated exact source contains a symlink or special entry: $invalid_tree_entry"
        /usr/bin/chmod -R u=rwX,go=rX "$GRADLE_SOURCE_BUILD"
        GRADLE_SOURCE_BUILD_ID="$(/usr/bin/stat -c '%d:%i' -- "$GRADLE_SOURCE_BUILD")"
        /usr/bin/python3 -I -S \
            "$GRADLE_SOURCE_AUTHORITY/scripts/verify-android-build-source.py" \
            --reference "$GRADLE_SOURCE_AUTHORITY" --candidate "$GRADLE_SOURCE_BUILD" \
            || die "recreated writable source does not match its exact commit authority"
        return 0
    fi
    GRADLE_SOURCE_COMMIT="$(online_source_git rev-parse --verify 'HEAD^{commit}')" \
        || die "cannot resolve the exact Gradle-warm source commit"
    GRADLE_SOURCE_TREE="$(online_source_git rev-parse --verify "${GRADLE_SOURCE_COMMIT}^{tree}")" \
        || die "cannot resolve the exact Gradle-warm source tree"
    [[ "$GRADLE_SOURCE_COMMIT" =~ ^[0-9a-f]{40}$|^[0-9a-f]{64}$ ]] \
        || die "Gradle-warm source commit ID is malformed"
    [[ "$GRADLE_SOURCE_TREE" =~ ^[0-9a-f]{40}$|^[0-9a-f]{64}$ ]] \
        || die "Gradle-warm source tree ID is malformed"
    verify_clean_live_checkout_state "before Gradle warming" \
        || die "Gradle warming requires one clean canonical committed source tree"
    invalid_tree_entry="$(
        online_source_git ls-tree -rz --full-tree "$GRADLE_SOURCE_COMMIT" \
            | /usr/bin/python3 -I -S -c '
import sys

for entry in sys.stdin.buffer.read().split(b"\0"):
    if not entry:
        continue
    metadata, path = entry.split(b"\t", 1)
    mode = metadata.split(b" ", 1)[0]
    if mode not in (b"100644", b"100755"):
        print("{} {}".format(mode.decode("ascii", "replace"), path.decode("utf-8", "replace")))
        break
'
    )" || die "cannot inspect the exact Gradle-warm source tree"
    [ -z "$invalid_tree_entry" ] \
        || die "Gradle-warm source commit contains a symlink or special entry: $invalid_tree_entry"
    if online_source_git grep -q -E 'export-(ignore|subst)' \
        "$GRADLE_SOURCE_COMMIT" -- .gitattributes '**/.gitattributes'
    then
        die "Gradle-warm source commit contains an archive-transforming Git attribute"
    else
        archive_attribute_status=$?
        [ "$archive_attribute_status" -eq 1 ] \
            || die "cannot inspect Gradle-warm source archive attributes"
    fi

    GRADLE_SOURCE_ARCHIVE="$ONLINE_FETCH_TMP/gradle-source.tar"
    GRADLE_SOURCE_AUTHORITY="$ONLINE_FETCH_TMP/gradle-source-authority"
    GRADLE_SOURCE_BUILD="$ONLINE_FETCH_TMP/gradle-source-build"
    [ ! -e "$GRADLE_SOURCE_ARCHIVE" ] && [ ! -L "$GRADLE_SOURCE_ARCHIVE" ] \
        || die "Gradle source archive path was not freshly absent"
    /usr/bin/install -d -m 0700 "$GRADLE_SOURCE_AUTHORITY" "$GRADLE_SOURCE_BUILD"
    online_source_git archive --format=tar "$GRADLE_SOURCE_COMMIT" >"$GRADLE_SOURCE_ARCHIVE" \
        || die "cannot archive the exact Gradle-warm source commit"
    [ -s "$GRADLE_SOURCE_ARCHIVE" ] && [ ! -L "$GRADLE_SOURCE_ARCHIVE" ] \
        || die "Gradle source archive is missing or invalid"
    /usr/bin/chmod 0400 "$GRADLE_SOURCE_ARCHIVE"
    GRADLE_SOURCE_ARCHIVE_SHA256="$(
        /usr/bin/sha256sum "$GRADLE_SOURCE_ARCHIVE" | /usr/bin/awk '{print $1}'
    )"
    "$TAR_BIN" --extract --file="$GRADLE_SOURCE_ARCHIVE" \
        --directory="$GRADLE_SOURCE_AUTHORITY" --no-same-owner --no-same-permissions \
        || die "cannot extract the Gradle source authority"
    "$TAR_BIN" --extract --file="$GRADLE_SOURCE_ARCHIVE" \
        --directory="$GRADLE_SOURCE_BUILD" --no-same-owner --no-same-permissions \
        || die "cannot extract the Gradle writable source"
    invalid_tree_entry="$(/usr/bin/find "$GRADLE_SOURCE_AUTHORITY" "$GRADLE_SOURCE_BUILD" \
        \( -type l -o \( ! -type d -a ! -type f \) \) -print -quit)" \
        || die "cannot inspect the Gradle source snapshots"
    [ -z "$invalid_tree_entry" ] \
        || die "Gradle source snapshot contains a symlink or special entry: $invalid_tree_entry"
    /usr/bin/chmod -R a=rX "$GRADLE_SOURCE_AUTHORITY"
    /usr/bin/chmod -R u=rwX,go=rX "$GRADLE_SOURCE_BUILD"
    GRADLE_SOURCE_BUILD_ID="$(/usr/bin/stat -c '%d:%i' -- "$GRADLE_SOURCE_BUILD")"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/verify-android-build-source.py" \
        --reference "$GRADLE_SOURCE_AUTHORITY" --candidate "$GRADLE_SOURCE_BUILD" \
        || die "Gradle writable source does not match its exact commit authority"
}

verify_gradle_source_unchanged() {
    local after_archive="$ONLINE_FETCH_TMP/gradle-source-after.tar" current status=0
    if ! /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/verify-android-build-source.py" \
        --reference "$GRADLE_SOURCE_AUTHORITY" --candidate "$GRADLE_SOURCE_BUILD" --allow-extras
    then
        echo "[FATAL] networked Gradle warming changed a committed source input" >&2
        status=1
    fi
    if current="$(online_source_git rev-parse --verify 'HEAD^{commit}')"; then
        if [ "$current" != "$GRADLE_SOURCE_COMMIT" ]; then
            echo "[FATAL] the live source commit changed during Gradle warming" >&2
            status=1
        fi
    else
        echo "[FATAL] cannot re-resolve the Gradle-warm source commit" >&2
        status=1
    fi
    if current="$(online_source_git rev-parse --verify "${GRADLE_SOURCE_COMMIT}^{tree}")"; then
        if [ "$current" != "$GRADLE_SOURCE_TREE" ]; then
            echo "[FATAL] the live source tree changed during Gradle warming" >&2
            status=1
        fi
    else
        echo "[FATAL] cannot re-resolve the Gradle-warm source tree" >&2
        status=1
    fi
    if ! verify_clean_live_checkout_state "after Gradle warming"; then
        status=1
    fi
    if [ -e "$after_archive" ] || [ -L "$after_archive" ]; then
        echo "[FATAL] Gradle source postcondition archive path was not freshly absent" >&2
        status=1
    elif online_source_git archive --format=tar "$GRADLE_SOURCE_COMMIT" >"$after_archive"; then
        if [ "$(/usr/bin/sha256sum "$after_archive" | /usr/bin/awk '{print $1}')" != "$GRADLE_SOURCE_ARCHIVE_SHA256" ]; then
            echo "[FATAL] Gradle source commit archive changed during warming" >&2
            status=1
        fi
        /usr/bin/rm -f -- "$after_archive"
    else
        echo "[FATAL] cannot rearchive the exact Gradle-warm source commit" >&2
        status=1
    fi
    return "$status"
}

retire_gradle_source_build() {
    [ -d "$GRADLE_SOURCE_BUILD" ] && [ ! -L "$GRADLE_SOURCE_BUILD" ] \
        && [ "$(/usr/bin/stat -c '%d:%i' -- "$GRADLE_SOURCE_BUILD")" = "$GRADLE_SOURCE_BUILD_ID" ] \
        || die "private Gradle writable source identity changed before retirement"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/restore-private-directory-modes.py" \
        --root "$GRADLE_SOURCE_BUILD" \
        --expected-identity "$GRADLE_SOURCE_BUILD_ID" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private Gradle source directory traversal"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/verify-private-tree-closure.py" \
        --remove-private-root "$GRADLE_SOURCE_BUILD" \
        --expected-identity "$GRADLE_SOURCE_BUILD_ID" \
        || die "cannot retire the private Gradle writable source"
    [ ! -e "$GRADLE_SOURCE_BUILD" ] && [ ! -L "$GRADLE_SOURCE_BUILD" ] \
        || die "private Gradle writable source survived retirement"
    GRADLE_SOURCE_BUILD=""
}

rewrite_android_sdk_cmdline_archive_arg() {
    local output_name="$1" replacement="$2"
    shift 2
    local -n output_arguments="$output_name"
    local index found=0
    output_arguments=("$@")
    for ((index = 0; index < ${#output_arguments[@]}; index++)); do
        if [ "${output_arguments[$index]}" = --cmdline-archive ]; then
            [ "$found" -eq 0 ] \
                || die "Android SDK arguments contain duplicate command-line archive options"
            [ "$((index + 1))" -lt "${#output_arguments[@]}" ] \
                || die "Android SDK command-line archive option has no value"
            output_arguments[$((index + 1))]="$replacement"
            found=1
            index=$((index + 1))
        fi
    done
    [ "$found" -eq 1 ] \
        || die "Android SDK arguments omit the command-line archive option"
}

prepare_gradle_jvm_input_projections() {
    local sdk_args=("$@")
    local projected_sdk_args=()
    local online_device
    online_device="$(/usr/bin/stat -c '%d' -- "$ONLINE_DIR")" \
        || die "cannot identify the canonical online-input filesystem"
    GRADLE_SDK_PROJECTION_ROOT="$(
        umask 077
        /usr/bin/mktemp -d "$ONLINE_FETCH_TMP/gradle-sdk-projection.XXXXXXXXXX"
    )" || die "cannot create guest-local Android SDK projection root"
    GRADLE_SDK_PROJECTION="$GRADLE_SDK_PROJECTION_ROOT/android-sdk"
    GRADLE_SDK_PROJECTED_CMDLINE_ARCHIVE="$GRADLE_SDK_PROJECTION_ROOT/android-cmdline-tools.zip"
    /usr/bin/cp --recursive --no-dereference --preserve=mode,timestamps \
        --no-preserve=ownership,xattr \
        -- "$ONLINE_DIR/android-sdk" "$GRADLE_SDK_PROJECTION" \
        || die "cannot project the exact Android SDK onto guest-local storage"
    /usr/bin/cp --no-dereference --preserve=mode,timestamps \
        --no-preserve=ownership,xattr \
        -- "$ONLINE_DIR/android-cmdline-tools.zip" "$GRADLE_SDK_PROJECTED_CMDLINE_ARCHIVE" \
        || die "cannot project the Android command-line-tools archive onto guest-local storage"
    GRADLE_SDK_PROJECTION_ROOT_ID="$(/usr/bin/stat -c '%d:%i' -- "$GRADLE_SDK_PROJECTION_ROOT")"
    GRADLE_SDK_PROJECTION_ID="$(/usr/bin/stat -c '%d:%i' -- "$GRADLE_SDK_PROJECTION")"
    [ "${GRADLE_SDK_PROJECTION_ID%%:*}" != "$online_device" ] \
        || die "Gradle JVM input projection is not guest-local storage"
    readonly GRADLE_SDK_PROJECTION_ROOT GRADLE_SDK_PROJECTION \
        GRADLE_SDK_PROJECTED_CMDLINE_ARCHIVE \
        GRADLE_SDK_PROJECTION_ROOT_ID GRADLE_SDK_PROJECTION_ID
    rewrite_android_sdk_cmdline_archive_arg \
        projected_sdk_args "$GRADLE_SDK_PROJECTED_CMDLINE_ARCHIVE" "${sdk_args[@]}"
    android_sdk_output_tool check-complete \
        --online "$GRADLE_SDK_PROJECTION_ROOT" "${projected_sdk_args[@]}" \
        || die "guest-local Android SDK projection differs from its canonical closure"
}

verify_gradle_jvm_input_projections() {
    local sdk_args=("$@")
    local projected_sdk_args=()
    rewrite_android_sdk_cmdline_archive_arg \
        projected_sdk_args "$GRADLE_SDK_PROJECTED_CMDLINE_ARCHIVE" "${sdk_args[@]}"
    android_sdk_output_tool check-complete \
        --online "$ONLINE_DIR" "${sdk_args[@]}" \
        || return 1
    android_sdk_output_tool check-complete \
        --online "$GRADLE_SDK_PROJECTION_ROOT" "${projected_sdk_args[@]}"
}

retire_gradle_jvm_input_projections() {
    [ -d "$GRADLE_SDK_PROJECTION_ROOT" ] && [ ! -L "$GRADLE_SDK_PROJECTION_ROOT" ] \
        && [ "$(/usr/bin/stat -c '%d:%i' -- "$GRADLE_SDK_PROJECTION_ROOT")" = "$GRADLE_SDK_PROJECTION_ROOT_ID" ] \
        || die "Android SDK projection root identity changed before retirement"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/restore-private-directory-modes.py" \
        --root "$GRADLE_SDK_PROJECTION_ROOT" --expected-identity "$GRADLE_SDK_PROJECTION_ROOT_ID" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore Android SDK projection traversal"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/verify-private-tree-closure.py" \
        --remove-private-root "$GRADLE_SDK_PROJECTION_ROOT" \
        --expected-identity "$GRADLE_SDK_PROJECTION_ROOT_ID" \
        || die "cannot retire guest-local Android SDK projection"
    [ ! -e "$GRADLE_SDK_PROJECTION_ROOT" ] && [ ! -L "$GRADLE_SDK_PROJECTION_ROOT" ] \
        || die "guest-local Android SDK projection survived retirement"
}

# ── The windows flutter ENGINE (precache --windows): ~780MB of windows-x64{,-profile,-release} ──
windows_engine_output_tool() {
    /usr/bin/python3 -I -S "$WINDOWS_ENGINE_OUTPUT_HELPER" "$@"
}

windows_engine_output_args() {
    printf '%s\0' \
        --uid "$ONLINE_FETCH_UID" \
        --gid "$ONLINE_FETCH_GID" \
        --flutter-version "$FLUTTER_VERSION" \
        --builder "$ANDROID_BUILDER_CONFIG_ID" \
        --source-sha256 "$SHA256_FLUTTER_LINUX" \
        --sha256 "$SHA256_FLUTTER_WIN_ENGINE" \
        --size "$SIZE_FLUTTER_WIN_ENGINE"
}

verify_windows_engine_source() {
    local phase="$1"
    local source="$ONLINE_DIR/flutter-${FLUTTER_VERSION}.tar.xz"
    [ -f "$source" ] && [ ! -L "$source" ] \
        || die "$phase: Flutter source archive is not one real file"
    [ "$(/usr/bin/stat -c '%s' -- "$source")" = "$SIZE_FLUTTER_LINUX" ] \
        || die "$phase: Flutter source archive length changed"
    verify_sha256 "$source" "$SHA256_FLUTTER_LINUX"
}

retire_windows_engine_staging() {
    local staging="$1" staging_id="$2" disposition
    local output_args=()
    mapfile -d '' output_args < <(windows_engine_output_args)
    disposition="$(
        windows_engine_output_tool recover \
            --online "$ONLINE_DIR" --staging "$staging" \
            "${output_args[@]}"
    )" || die "cannot reconcile private Windows-engine staging"
    log "Windows-engine staging reconciliation: $disposition"
    /usr/bin/python3 -I -S \
        "$LIB_DIR/restore-private-directory-modes.py" \
        --root "$staging" --expected-identity "$staging_id" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private Windows-engine staging traversal"
    /usr/bin/python3 -I -S \
        "$LIB_DIR/verify-private-tree-closure.py" \
        --remove-private-root "$staging" --expected-identity "$staging_id" \
        || die "cannot retire private Windows-engine staging"
    [ ! -e "$staging" ] && [ ! -L "$staging" ] \
        || die "private Windows-engine staging survived retirement"
}

recover_windows_engine_staging() {
    local stale=() staging staging_id
    mapfile -d '' stale < <(
        /usr/bin/find "$ONLINE_DIR" -mindepth 1 -maxdepth 1 \
            -name ".rustdesk-windows-engine.*" -print0
    )
    for staging in "${stale[@]}"; do
        [ -d "$staging" ] && [ ! -L "$staging" ] \
            || die "reserved Windows-engine staging entry is not one real directory: $staging"
        staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
        retire_windows_engine_staging "$staging" "$staging_id"
    done
}

# ── The Windows Flutter engine (`precache --windows`) ────────
# The §12.2 golden provision's in-VM download stalls over guest slirp NAT, so the
# pinned Linux SDK acquires the host-independent Windows engine here.
# The networked tool sees the source archive read-only and one private output inode
# writable. It never sees the online root or the durable output name. An independent
# networkless process verifies the exact digest and closed 73-file tar contract
# before descriptor-relative, durable, no-clobber publication.
stage_windows_engine() {
    local builder="$ANDROID_BUILDER_CONFIG_ID"
    local status=0 source_status=0 output_status=0 semantic_status=0
    local publication_status=0 lock_fd staging staging_id
    local source="$ONLINE_DIR/flutter-${FLUTTER_VERSION}.tar.xz"
    local destination="$ONLINE_DIR/flutter-windows-engine.tar.gz"
    local output_args=()
    load_image android-builder
    [ -f "$WINDOWS_ENGINE_OUTPUT_HELPER" ] \
        && [ ! -L "$WINDOWS_ENGINE_OUTPUT_HELPER" ] \
        || die "Windows-engine output helper is not one real source file"
    (verify_windows_engine_source "before Windows-engine transaction")
    mapfile -d '' output_args < <(windows_engine_output_args)
    exec {lock_fd}<"$ONLINE_DIR" \
        || die "cannot open the online root for Windows-engine serialization"
    "$FLOCK_BIN" --exclusive --nonblock "$lock_fd" \
        || die "another online-output transaction already owns the online root"
    recover_windows_engine_staging
    if [ -e "$destination" ] || [ -L "$destination" ]; then
        windows_engine_output_tool check-complete \
            --online "$ONLINE_DIR" "${output_args[@]}" \
            || die "existing Windows-engine archive is incomplete or unsafe"
        (verify_windows_engine_source "after Windows-engine occupied-output validation")
        "$FLOCK_BIN" --unlock "$lock_fd" \
            || die "cannot release the Windows-engine transaction lock"
        exec {lock_fd}<&-
        log "Windows Flutter engine already staged and exactly validated"
        return 0
    fi
    staging="$(
        umask 077
        /usr/bin/mktemp -d "$ONLINE_DIR/.rustdesk-windows-engine.XXXXXXXXXX"
    )" || die "cannot create same-filesystem private Windows-engine staging"
    staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
    if ! windows_engine_output_tool prepare \
        --online "$ONLINE_DIR" --staging "$staging" \
        "${output_args[@]}"
    then
        /usr/bin/python3 -I -S \
            "$LIB_DIR/restore-private-directory-modes.py" \
            --root "$staging" --expected-identity "$staging_id" \
            --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
            || die "failed Windows-engine preparation left non-restorable staging"
        /usr/bin/python3 -I -S \
            "$LIB_DIR/verify-private-tree-closure.py" \
            --remove-private-root "$staging" --expected-identity "$staging_id" \
            || die "failed Windows-engine preparation left non-retirable staging"
        die "cannot prepare private Windows-engine staging"
    fi
    log "acquiring the pinned Windows Flutter engine into one private output"
    online_docker_run \
        --env FLUTTER_VERSION="$FLUTTER_VERSION" \
        --env SHA256_FLUTTER_WIN_ENGINE="$SHA256_FLUTTER_WIN_ENGINE" \
        --env SIZE_FLUTTER_WIN_ENGINE="$SIZE_FLUTTER_WIN_ENGINE" \
        --mount "type=bind,source=$source,target=/inputs/flutter.tar.xz,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$staging/output,target=/outputs/engine.tar.gz" \
        "$(online_fetch_builder_runtime_ref "$builder")" /bin/bash --noprofile --norc -euo pipefail -c '
            umask 077
            /usr/bin/mkdir -p /tmp/toolchain /tmp/home
            /usr/bin/tar -C /tmp/toolchain -xf /inputs/flutter.tar.xz
            export HOME=/tmp/home
            export CI=true
            export FLUTTER_SUPPRESS_ANALYTICS=true
            export GIT_CONFIG_NOSYSTEM=1
            export GIT_CONFIG_GLOBAL=/dev/null
            export GIT_ATTR_NOSYSTEM=1
            export GIT_NO_REPLACE_OBJECTS=1
            export GIT_OPTIONAL_LOCKS=0
            export PATH=/tmp/toolchain/flutter/bin:/tmp/toolchain/flutter/bin/cache/dart-sdk/bin:/usr/bin:/bin
            cd /tmp/toolchain/flutter
            flutter precache --windows >/dev/null
            {
                /usr/bin/find \
                    bin/cache/artifacts/engine/windows-x64 \
                    bin/cache/artifacts/engine/windows-x64-profile \
                    bin/cache/artifacts/engine/windows-x64-release \
                    -type f -print
                /usr/bin/printf "%s\n" \
                    bin/cache/libimobiledevice.stamp \
                    bin/cache/libusbmuxd.stamp \
                    bin/cache/windows-sdk.stamp
            } | /usr/bin/sort -u > /tmp/stage.txt
            [ "$(/usr/bin/wc -l < /tmp/stage.txt)" -eq 73 ] || {
                echo "precache output does not match the exact 73-file Windows projection: got $(/usr/bin/wc -l < /tmp/stage.txt) (debug=$(/usr/bin/find bin/cache/artifacts/engine/windows-x64 -type f -print | /usr/bin/wc -l), profile=$(/usr/bin/find bin/cache/artifacts/engine/windows-x64-profile -type f -print | /usr/bin/wc -l), release=$(/usr/bin/find bin/cache/artifacts/engine/windows-x64-release -type f -print | /usr/bin/wc -l))" >&2
                exit 1
            }
            /usr/bin/find \
                bin/cache/artifacts/engine/windows-x64 \
                bin/cache/artifacts/engine/windows-x64-profile \
                bin/cache/artifacts/engine/windows-x64-release \
                -type f -exec /usr/bin/chmod 0666 {} +
            /usr/bin/chmod 0644 \
                bin/cache/artifacts/engine/windows-x64/gen_snapshot.exe \
                bin/cache/artifacts/engine/windows-x64-profile/gen_snapshot.exe \
                bin/cache/artifacts/engine/windows-x64-release/gen_snapshot.exe \
                bin/cache/libimobiledevice.stamp \
                bin/cache/libusbmuxd.stamp \
                bin/cache/windows-sdk.stamp
            /usr/bin/tar --sort=name --mtime=@1700000000 \
                --owner=0 --group=0 --numeric-owner \
                -cf - -T /tmp/stage.txt \
                | /usr/bin/gzip -n -9 \
                | /usr/bin/python3 -c "import os
import sys
limit = int(os.environ[\"SIZE_FLUTTER_WIN_ENGINE\"])
written = 0
while True:
    block = sys.stdin.buffer.read(1024 * 1024)
    if not block:
        break
    if written + len(block) > limit:
        raise SystemExit(\"Windows engine output exceeded its byte bound\")
    sys.stdout.buffer.write(block)
    written += len(block)
if written != limit:
    raise SystemExit(\"Windows engine output length differs from its pin\")
" > /outputs/engine.tar.gz
            got="$(
                /usr/bin/sha256sum /outputs/engine.tar.gz \
                    | /usr/bin/cut -d" " -f1
            )"
            [ "$got" = "$SHA256_FLUTTER_WIN_ENGINE" ] || {
                echo "Windows engine SHA-256 mismatch: got $got" >&2
                exit 1
            }
        ' || status=$?
    (verify_windows_engine_source "after Windows-engine producer") \
        || source_status=$?
    windows_engine_output_tool verify \
        --online "$ONLINE_DIR" --staging "$staging" \
        "${output_args[@]}" \
        || output_status=$?
    if [ "$status" -eq 0 ] \
       && [ "$source_status" -eq 0 ] \
       && [ "$output_status" -eq 0 ]; then
        online_docker_run_offline \
            --mount "type=bind,source=$WINDOWS_ENGINE_OUTPUT_HELPER,target=/authority/online-windows-engine-output.py,readonly,bind-recursive=disabled" \
            --mount "type=bind,source=$staging/output,target=/inputs/engine.tar.gz,readonly,bind-recursive=disabled" \
            "$(online_fetch_builder_runtime_ref "$builder")" /usr/bin/python3 -I -S \
                /authority/online-windows-engine-output.py verify-archive \
                --archive /inputs/engine.tar.gz \
                --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
                --sha256 "$SHA256_FLUTTER_WIN_ENGINE" \
                --size "$SIZE_FLUTTER_WIN_ENGINE" \
                || semantic_status=$?
    else
        semantic_status=1
    fi
    (verify_windows_engine_source "after Windows-engine semantic validation") \
        || source_status=$?
    if [ "$status" -eq 0 ] \
       && [ "$source_status" -eq 0 ] \
       && [ "$output_status" -eq 0 ] \
       && [ "$semantic_status" -eq 0 ]; then
        windows_engine_output_tool publish \
            --online "$ONLINE_DIR" --staging "$staging" \
            "${output_args[@]}" \
            || publication_status=$?
    fi
    retire_windows_engine_staging "$staging" "$staging_id"
    "$FLOCK_BIN" --unlock "$lock_fd" \
        || die "cannot release the Windows-engine transaction lock"
    exec {lock_fd}<&-
    [ "$source_status" -eq 0 ] || die "Windows-engine source postcondition failed"
    [ "$output_status" -eq 0 ] || die "Windows-engine output postcondition failed"
    [ "$status" -eq 0 ] || die "Windows-engine acquisition producer failed"
    [ "$semantic_status" -eq 0 ] || die "Windows-engine semantic replay failed"
    [ "$publication_status" -eq 0 ] || die "Windows-engine publication failed"
    log "Windows Flutter engine acquired, independently validated, and checked-published"
}

# ── The Windows flutter_tools Pub cache (§12.2): exact hosted closure ───────────
flutter_pub_cache_output_tool() {
    [ -n "${GRADLE_SOURCE_AUTHORITY:-}" ] \
        || die "Flutter Pub-cache output authority requires the exact source snapshot"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/online-flutter-pub-cache-output.py" "$@"
}

flutter_pub_cache_output_args() {
    local source_digest="$1"
    printf '%s\0' \
        --uid "$ONLINE_FETCH_UID" \
        --gid "$ONLINE_FETCH_GID" \
        --flutter-version "$FLUTTER_VERSION" \
        --builder "$ANDROID_BUILDER_CONFIG_ID" \
        --source-digest "$source_digest" \
        --flutter-source-sha256 "$SHA256_FLUTTER_LINUX" \
        --flutter-tools-lock-sha256 "$SHA256_FLUTTER_TOOLS_LOCK" \
        --sha256 "$SHA256_FLUTTER_PUB_CACHE" \
        --size "$SIZE_FLUTTER_PUB_CACHE"
}

verify_flutter_pub_cache_source() {
    local phase="$1" receipt
    receipt="$(
        pub_cache_output_tool check-complete \
            --online "$ONLINE_DIR" \
            --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID"
    )" || die "$phase: Pub-cache source projection is incomplete or unsafe"
    if [[ "$receipt" =~ ^sha256=([0-9a-f]{64})$ ]]; then
        printf '%s\n' "${BASH_REMATCH[1]}"
    else
        die "$phase: Pub-cache source validator returned a malformed receipt"
    fi
}

verify_flutter_pub_cache_flutter_source() {
    local phase="$1" source="$ONLINE_DIR/flutter-${FLUTTER_VERSION}.tar.xz"
    [ -f "$source" ] && [ ! -L "$source" ] \
        || die "$phase: Flutter source archive is not one real file"
    [ "$(/usr/bin/stat -c '%s' -- "$source")" = "$SIZE_FLUTTER_LINUX" ] \
        || die "$phase: Flutter source archive length changed"
    verify_sha256 "$source" "$SHA256_FLUTTER_LINUX"
}

retire_flutter_pub_cache_staging() {
    local staging="$1" staging_id="$2" source_digest="$3" disposition
    local output_args=()
    mapfile -d '' output_args < <(flutter_pub_cache_output_args "$source_digest")
    disposition="$(
        flutter_pub_cache_output_tool recover \
            --online "$ONLINE_DIR" --staging "$staging" \
            "${output_args[@]}"
    )" || die "cannot reconcile private Flutter Pub-cache staging"
    log "Flutter Pub-cache staging reconciliation: $disposition"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/restore-private-directory-modes.py" \
        --root "$staging" --expected-identity "$staging_id" \
        --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
        || die "cannot restore private Flutter Pub-cache staging traversal"
    /usr/bin/python3 -I -S \
        "$GRADLE_SOURCE_AUTHORITY/scripts/verify-private-tree-closure.py" \
        --remove-private-root "$staging" --expected-identity "$staging_id" \
        || die "cannot retire private Flutter Pub-cache staging"
    [ ! -e "$staging" ] && [ ! -L "$staging" ] \
        || die "private Flutter Pub-cache staging survived retirement"
}

recover_flutter_pub_cache_staging() {
    local source_digest="$1"
    local stale=() staging staging_id
    mapfile -d '' stale < <(
        /usr/bin/find "$ONLINE_DIR" -mindepth 1 -maxdepth 1 \
            -name ".rustdesk-flutter-pub-cache.*" -print0
    )
    for staging in "${stale[@]}"; do
        [ -d "$staging" ] && [ ! -L "$staging" ] \
            || die "reserved Flutter Pub-cache staging entry is not one real directory: $staging"
        staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
        retire_flutter_pub_cache_staging \
            "$staging" "$staging_id" "$source_digest"
    done
}

verify_flutter_pub_cache_archive_resolution() {
    local archive="$1" builder="$ANDROID_BUILDER_CONFIG_ID"
    local source="$ONLINE_DIR/flutter-${FLUTTER_VERSION}.tar.xz"
    [ -f "$archive" ] && [ ! -L "$archive" ] \
        || die "Flutter Pub-cache semantic input is not one real file"
    online_docker_run_pub_semantic \
        --mount "type=bind,source=$source,target=/inputs/flutter.tar.xz,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$archive,target=/inputs/pub-cache.tar.gz,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$GRADLE_SOURCE_AUTHORITY/scripts/online-flutter-pub-cache-output.py,target=/authority/online-flutter-pub-cache-output.py,readonly,bind-recursive=disabled" \
        --env "RUSTDESK_FLUTTER_VERSION=$FLUTTER_VERSION" \
        --env "RUSTDESK_FLUTTER_TOOLS_LOCK_SHA256=$SHA256_FLUTTER_TOOLS_LOCK" \
        --env "RUSTDESK_FLUTTER_PUB_CACHE_SHA256=$SHA256_FLUTTER_PUB_CACHE" \
        --env "RUSTDESK_FLUTTER_PUB_CACHE_SIZE=$SIZE_FLUTTER_PUB_CACHE" \
        "$(online_fetch_builder_runtime_ref "$builder")" /bin/bash --noprofile --norc -euo pipefail -c '
        umask 077
        /usr/bin/mkdir /tmp/toolchain /tmp/pub-cache /tmp/home
        /usr/bin/cp /inputs/pub-cache.tar.gz /tmp/pub-cache.tar.gz
        /usr/bin/chmod 0400 /tmp/pub-cache.tar.gz
        /usr/bin/python3 -I -S \
            /authority/online-flutter-pub-cache-output.py verify-archive \
            --archive /tmp/pub-cache.tar.gz \
            --uid "'"$ONLINE_FETCH_UID"'" --gid "'"$ONLINE_FETCH_GID"'" \
            --sha256 "$RUSTDESK_FLUTTER_PUB_CACHE_SHA256" \
            --size "$RUSTDESK_FLUTTER_PUB_CACHE_SIZE"
        /usr/bin/tar -C /tmp/toolchain --extract --file=/inputs/flutter.tar.xz \
            --no-same-owner --no-same-permissions
        /usr/bin/tar -C /tmp/pub-cache --extract --file=/tmp/pub-cache.tar.gz \
            --no-same-owner --no-same-permissions
        export HOME=/tmp/home
        export PUB_CACHE=/tmp/pub-cache
        export PUB_HOSTED_URL=https://pub.dev
        export CI=true
        export FLUTTER_SUPPRESS_ANALYTICS=true
        export GIT_CONFIG_NOSYSTEM=1
        export GIT_CONFIG_GLOBAL=/dev/null
        export GIT_ATTR_NOSYSTEM=1
        export GIT_NO_REPLACE_OBJECTS=1
        export GIT_OPTIONAL_LOCKS=0
        export PATH=/tmp/toolchain/flutter/bin:/tmp/toolchain/flutter/bin/cache/dart-sdk/bin:/usr/bin:/bin
        tools=/tmp/toolchain/flutter/packages/flutter_tools
        before="$(
            /usr/bin/sha256sum "$tools/pubspec.lock" \
                | /usr/bin/cut -d" " -f1
        )"
        [ "$before" = "$RUSTDESK_FLUTTER_TOOLS_LOCK_SHA256" ]
        (
            cd "$tools"
            dart pub get --offline --enforce-lockfile >/dev/null
        )
        after="$(
            /usr/bin/sha256sum "$tools/pubspec.lock" \
                | /usr/bin/cut -d" " -f1
        )"
        [ "$after" = "$before" ]
    '
}

# Flutter's Windows SDK bundles only flutter_tools runtime dependencies. The
# exact hosted + hosted-hashes projection supplies its locked development closure
# to the networkless Windows provision. Packaging is itself offline: the complete
# source cache is read-only, one pre-created private inode is the only writable
# host mount, and an independent process validates the complete logical archive
# and resolves the pinned flutter_tools lock before no-clobber publication.
stage_flutter_pub_cache() {
    local builder="$ANDROID_BUILDER_CONFIG_ID"
    local status=0 source_status=0 input_status=0 output_status=0
    local semantic_status=0 publication_status=0 lock_fd staging staging_id
    local source_digest after_digest
    local destination="$ONLINE_DIR/flutter-pub-cache.tar.gz"
    local source="$ONLINE_DIR/flutter-${FLUTTER_VERSION}.tar.xz"
    local output_args=()
    load_image android-builder
    prepare_gradle_source
    retire_gradle_source_build
    [ -f "$FLUTTER_PUB_CACHE_OUTPUT_HELPER" ] \
        && [ ! -L "$FLUTTER_PUB_CACHE_OUTPUT_HELPER" ] \
        || die "Flutter Pub-cache output helper is not one real source file"
    [ -f "$GRADLE_SOURCE_AUTHORITY/scripts/online-flutter-pub-cache-output.py" ] \
        && [ ! -L "$GRADLE_SOURCE_AUTHORITY/scripts/online-flutter-pub-cache-output.py" ] \
        || die "exact source authority lacks the Flutter Pub-cache output helper"
    verify_flutter_pub_cache_flutter_source \
        "before Flutter Pub-cache transaction"
    exec {lock_fd}<"$ONLINE_DIR" \
        || die "cannot open the online root for Flutter Pub-cache serialization"
    "$FLOCK_BIN" --exclusive --nonblock "$lock_fd" \
        || die "another online-output transaction already owns the online root"
    source_digest="$(
        verify_flutter_pub_cache_source \
            "before Flutter Pub-cache transaction"
    )"
    mapfile -d '' output_args < <(flutter_pub_cache_output_args "$source_digest")
    recover_flutter_pub_cache_staging "$source_digest"
    if [ -e "$destination" ] || [ -L "$destination" ]; then
        flutter_pub_cache_output_tool check-complete \
            --online "$ONLINE_DIR" "${output_args[@]}" \
            || die "existing Flutter Pub-cache archive is incomplete or unsafe"
        verify_flutter_pub_cache_archive_resolution "$destination" \
            || die "existing Flutter Pub-cache archive fails offline flutter_tools resolution"
        after_digest="$(
            verify_flutter_pub_cache_source \
                "after occupied Flutter Pub-cache validation"
        )"
        [ "$after_digest" = "$source_digest" ] \
            || die "Pub-cache source changed during occupied-output validation"
        verify_flutter_pub_cache_flutter_source \
            "after occupied Flutter Pub-cache validation"
        "$FLOCK_BIN" --unlock "$lock_fd" \
            || die "cannot release the Flutter Pub-cache transaction lock"
        exec {lock_fd}<&-
        log "Windows flutter_tools Pub cache already staged and exactly validated"
        return 0
    fi
    staging="$(
        umask 077
        /usr/bin/mktemp -d \
            "$ONLINE_DIR/.rustdesk-flutter-pub-cache.XXXXXXXXXX"
    )" || die "cannot create same-filesystem private Flutter Pub-cache staging"
    staging_id="$(/usr/bin/stat -c '%d:%i' -- "$staging")"
    if ! flutter_pub_cache_output_tool prepare \
        --online "$ONLINE_DIR" --staging "$staging" \
        "${output_args[@]}"
    then
        /usr/bin/python3 -I -S \
            "$GRADLE_SOURCE_AUTHORITY/scripts/restore-private-directory-modes.py" \
            --root "$staging" --expected-identity "$staging_id" \
            --owner "$ONLINE_FETCH_UID" --group "$ONLINE_FETCH_GID" \
            || die "failed Flutter Pub-cache preparation left non-restorable staging"
        /usr/bin/python3 -I -S \
            "$GRADLE_SOURCE_AUTHORITY/scripts/verify-private-tree-closure.py" \
            --remove-private-root "$staging" --expected-identity "$staging_id" \
            || die "failed Flutter Pub-cache preparation left non-retirable staging"
        die "cannot prepare private Flutter Pub-cache staging"
    fi
    log "packaging the exact flutter_tools Pub cache into one private output"
    online_docker_run_offline \
        --mount "type=bind,source=$ONLINE_DIR/pub-cache,target=/inputs/pub-cache,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$source,target=/inputs/flutter.tar.xz,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$GRADLE_SOURCE_AUTHORITY/scripts/online-flutter-pub-cache-output.py,target=/authority/online-flutter-pub-cache-output.py,readonly,bind-recursive=disabled" \
        --mount "type=bind,source=$staging/output,target=/outputs/pub-cache.tar.gz" \
        --env "RUSTDESK_FLUTTER_TOOLS_LOCK_SHA256=$SHA256_FLUTTER_TOOLS_LOCK" \
        --env "RUSTDESK_FLUTTER_PUB_CACHE_SHA256=$SHA256_FLUTTER_PUB_CACHE" \
        --env "RUSTDESK_FLUTTER_PUB_CACHE_SIZE=$SIZE_FLUTTER_PUB_CACHE" \
        "$(online_fetch_builder_runtime_ref "$builder")" /bin/bash --noprofile --norc -euo pipefail -c '
        export LC_ALL=C
        lock=/tmp/flutter-tools.pubspec.lock
        /usr/bin/tar -xOf /inputs/flutter.tar.xz \
            flutter/packages/flutter_tools/pubspec.lock >"$lock"
        [ "$(/usr/bin/sha256sum "$lock" | /usr/bin/cut -d" " -f1)" \
            = "$RUSTDESK_FLUTTER_TOOLS_LOCK_SHA256" ]
        cd /inputs/pub-cache
        /usr/bin/python3 -I -S \
            /authority/online-flutter-pub-cache-output.py \
            write-projection-manifest \
            --cache /inputs/pub-cache --lockfile "$lock" \
            --lock-sha256 "$RUSTDESK_FLUTTER_TOOLS_LOCK_SHA256" \
            | /usr/bin/tar --null --verbatim-files-from --no-recursion \
            --hard-dereference --sort=name --mtime=@1700000000 \
            --owner=0 --group=0 --numeric-owner \
            --mode="u+rwX,go+rX,go-w" \
            --files-from=- -cf - \
            | /usr/bin/python3 -I -S \
                /authority/online-flutter-pub-cache-output.py normalize-tar \
            | /usr/bin/gzip -n -9 \
            | /usr/bin/python3 -I -S \
                /authority/online-flutter-pub-cache-output.py write-bounded \
                --output /outputs/pub-cache.tar.gz \
                --uid "'"$ONLINE_FETCH_UID"'" --gid "'"$ONLINE_FETCH_GID"'" \
                --sha256 "$RUSTDESK_FLUTTER_PUB_CACHE_SHA256" \
                --size "$RUSTDESK_FLUTTER_PUB_CACHE_SIZE"
    ' || status=$?
    if after_digest="$(
        verify_flutter_pub_cache_source \
            "after Flutter Pub-cache producer"
    )"; then
        [ "$after_digest" = "$source_digest" ] || source_status=1
    else
        source_status=1
    fi
    verify_flutter_pub_cache_flutter_source \
        "after Flutter Pub-cache producer" \
        || input_status=$?
    flutter_pub_cache_output_tool verify \
        --online "$ONLINE_DIR" --staging "$staging" \
        "${output_args[@]}" \
        || output_status=$?
    if [ "$status" -eq 0 ] \
       && [ "$source_status" -eq 0 ] \
       && [ "$input_status" -eq 0 ] \
       && [ "$output_status" -eq 0 ]; then
        verify_flutter_pub_cache_archive_resolution "$staging/output" \
            || semantic_status=$?
    else
        semantic_status=1
    fi
    if after_digest="$(
        verify_flutter_pub_cache_source \
            "after Flutter Pub-cache semantic validation"
    )"; then
        [ "$after_digest" = "$source_digest" ] || source_status=1
    else
        source_status=1
    fi
    verify_flutter_pub_cache_flutter_source \
        "after Flutter Pub-cache semantic validation" \
        || input_status=$?
    if [ "$status" -eq 0 ] \
       && [ "$source_status" -eq 0 ] \
       && [ "$input_status" -eq 0 ] \
       && [ "$output_status" -eq 0 ] \
       && [ "$semantic_status" -eq 0 ]; then
        flutter_pub_cache_output_tool publish \
            --online "$ONLINE_DIR" --staging "$staging" \
            "${output_args[@]}" \
            || publication_status=$?
    fi
    retire_flutter_pub_cache_staging \
        "$staging" "$staging_id" "$source_digest"
    "$FLOCK_BIN" --unlock "$lock_fd" \
        || die "cannot release the Flutter Pub-cache transaction lock"
    exec {lock_fd}<&-
    [ "$source_status" -eq 0 ] || die "Flutter Pub-cache source postcondition failed"
    [ "$input_status" -eq 0 ] || die "Flutter source postcondition failed"
    [ "$output_status" -eq 0 ] || die "Flutter Pub-cache output postcondition failed"
    [ "$status" -eq 0 ] || die "Flutter Pub-cache packager failed"
    [ "$semantic_status" -eq 0 ] || die "Flutter Pub-cache semantic replay failed"
    [ "$publication_status" -eq 0 ] || die "Flutter Pub-cache publication failed"
    log "Windows flutter_tools Pub cache exactly validated and checked-published"
}

# ── The exact signed WiX v4.0.5 NuGet source (§12.2 milestone-2, the .msi) ──────
# NuGet itself owns package signature verification and global-cache extraction.
# Acquire only the exact SDK + five extension .nupkg files through the common
# bounded transaction. The Windows guest consumes this directory as a read-only
# local package source, requires the pinned WiX author certificate, and restores
# into a fresh private global-packages directory with its committed lock file.
stage_windows_wix_nuget() {
    stage_archive_bundle wix "$ONLINE_DIR" .rustdesk-wix-nuget-packages \
        "fixed signed WiX NuGet packages"
    /usr/bin/python3 -I -S "$WIX_NUGET_RETIRE_HELPER" retire \
        --online "$ONLINE_DIR" \
        --uid "$ONLINE_FETCH_UID" --gid "$ONLINE_FETCH_GID" \
        --package "wix-nuget-packages/wixtoolset.firewall.wixext.${WIX_NUGET_VERSION}.nupkg" "$SIZE_WIX_NUGET_FIREWALL" "$SHA256_WIX_NUGET_FIREWALL" \
        --package "wix-nuget-packages/wixtoolset.heat.${WIX_NUGET_VERSION}.nupkg" "$SIZE_WIX_NUGET_HEAT" "$SHA256_WIX_NUGET_HEAT" \
        --package "wix-nuget-packages/wixtoolset.netfx.wixext.${WIX_NUGET_VERSION}.nupkg" "$SIZE_WIX_NUGET_NETFX" "$SHA256_WIX_NUGET_NETFX" \
        --package "wix-nuget-packages/wixtoolset.sdk.${WIX_NUGET_VERSION}.nupkg" "$SIZE_WIX_NUGET_SDK" "$SHA256_WIX_NUGET_SDK" \
        --package "wix-nuget-packages/wixtoolset.ui.wixext.${WIX_NUGET_VERSION}.nupkg" "$SIZE_WIX_NUGET_UI" "$SHA256_WIX_NUGET_UI" \
        --package "wix-nuget-packages/wixtoolset.util.wixext.${WIX_NUGET_VERSION}.nupkg" "$SIZE_WIX_NUGET_UTIL" "$SHA256_WIX_NUGET_UTIL" \
        --legacy-six-size "$SIZE_WIX_NUGET_LEGACY_SIX" \
        --legacy-six-sha256 "$SHA256_WIX_NUGET_LEGACY_SIX" \
        --legacy-eight-size "$SIZE_WIX_NUGET_LEGACY_EIGHT" \
        --legacy-eight-sha256 "$SHA256_WIX_NUGET_LEGACY_EIGHT"
    log "exact signed WiX local-feed packages staged; obsolete expanded-cache archive absent"
}

main() {
    if [ "${1:-}" != "--debian-systemd-smoke-image" ]; then
        prepare_online_root
    fi
    case "${1:-}" in
        --fixed-archives)
            [ "$#" -eq 1 ] || die "--fixed-archives takes no arguments"
            stage_fixed_archives
            return 0
            ;;
        --vcpkg-distfiles)
            [ "$#" -eq 1 ] || die "--vcpkg-distfiles takes no arguments"
            stage_libvpx_distfiles
            return 0
            ;;
        --windows-check-inputs)
            [ "$#" -eq 1 ] || die "--windows-check-inputs takes no arguments"
            stage_windows_check_inputs
            return 0
            ;;
        --windows-golden-inputs)
            [ "$#" -eq 1 ] || die "--windows-golden-inputs takes no arguments"
            stage_windows_golden_inputs
            return 0
            ;;
        --next-rust)
            [ "$#" -eq 1 ] || die "--next-rust takes no arguments"
            stage_next_rust
            return 0
            ;;
        --windows-evaluation-media)
            [ "$#" -eq 1 ] || die "--windows-evaluation-media takes no arguments"
            stage_windows_evaluation_media
            return 0
            ;;
        --wix-nuget-packages)
            [ "$#" -eq 1 ] || die "--wix-nuget-packages takes no arguments"
            stage_windows_wix_nuget
            return 0
            ;;
        --maintenance-stage-pa-runtime-candidate)
            [ "$#" -eq 1 ] || die "--maintenance-stage-pa-runtime-candidate takes no arguments"
            maintenance_stage_pa_runtime_candidate
            return 0
            ;;
        --maintenance-stage-polkit-runtime-candidate)
            [ "$#" -eq 1 ] || die "--maintenance-stage-polkit-runtime-candidate takes no arguments"
            maintenance_stage_polkit_runtime_candidate
            return 0
            ;;
        --maintenance-discover-android-emulator-inputs)
            [ "$#" -eq 1 ] \
                || die "--maintenance-discover-android-emulator-inputs takes no arguments"
            maintenance_discover_android_emulator_inputs
            return 0
            ;;
        --maintenance-discover-rust-android-x86-input)
            [ "$#" -eq 1 ] \
                || die "--maintenance-discover-rust-android-x86-input takes no arguments"
            maintenance_discover_rust_android_x86_input
            return 0
            ;;
        --maintenance-discover-gradle-dependencies)
            [ "$#" -eq 1 ] || die "--maintenance-discover-gradle-dependencies takes no arguments"
            maintenance_discover_gradle_dependencies
            return 0
            ;;
        --maintenance-stage-android-emulator-inputs)
            [ "$#" -eq 1 ] \
                || die "--maintenance-stage-android-emulator-inputs takes no arguments"
            stage_android_emulator_inputs_candidate
            return 0
            ;;
        --maintenance-stage-rust-android-x86-input)
            [ "$#" -eq 1 ] \
                || die "--maintenance-stage-rust-android-x86-input takes no arguments"
            stage_rust_android_x86_input_candidate
            return 0
            ;;
        --rust-test-inputs)
            [ "$#" -eq 1 ] || die "--rust-test-inputs takes no arguments"
            stage_rust_test_inputs
            return 0
            ;;
        --flutter-inputs)
            [ "$#" -eq 1 ] || die "--flutter-inputs takes no arguments"
            stage_flutter_inputs
            return 0
            ;;
        --flutter-test-inputs)
            [ "$#" -eq 1 ] || die "--flutter-test-inputs takes no arguments"
            stage_flutter_test_inputs
            return 0
            ;;
        --flutter-peer-archives)
            [ "$#" -eq 1 ] || die "--flutter-peer-archives takes no arguments"
            /usr/bin/python3 -I -S "$FIXED_ARCHIVE_HELPER" self-test
            stage_flutter_peer_archives
            return 0
            ;;
        --flutter-peer-inputs)
            [ "$#" -eq 1 ] || die "--flutter-peer-inputs takes no arguments"
            stage_flutter_peer_inputs
            return 0
            ;;
        --android-build-inputs)
            [ "$#" -eq 1 ] || die "--android-build-inputs takes no arguments"
            stage_android_build_inputs
            return 0
            ;;
        --build-*-image)
            [ "$#" -eq 1 ] || die "$1 takes no arguments"
            request=${1#--build-}
            build_image "${request%-image}"
            return 0
            ;;
        --devcheck-image)
            [ "$#" -eq 1 ] || die "--devcheck-image takes no arguments"
            load_image devcheck
            return 0
            ;;
        --apple-check-image)
            [ "$#" -eq 1 ] || die "--apple-check-image takes no arguments"
            load_image apple-check
            return 0
            ;;
        --maintenance-print-online-closure)
            [ "$#" -eq 1 ] || die "--maintenance-print-online-closure takes no arguments"
            python3 "$LIB_DIR/online-input-provenance.py" maintenance-print-root --tree "$ONLINE_DIR"
            return 0
            ;;
        --maintenance-print-cargo-vendor-candidate)
            [ "$#" -eq 1 ] \
                || die "--maintenance-print-cargo-vendor-candidate takes no arguments"
            maintenance_print_cargo_vendor_candidate
            return 0
            ;;
        --maintenance-write-online-closure)
            [ "$#" -eq 1 ] || die "--maintenance-write-online-closure takes no arguments"
            python3 "$LIB_DIR/online-input-provenance.py" maintenance-write-record --tree "$ONLINE_DIR"
            return 0
            ;;
        --verify-offline-inputs)
            [ "$#" -eq 1 ] || die "--verify-offline-inputs takes no arguments"
            verify_online_pinned_archives
            load_image deb-builder
            load_image android-builder
            load_image win-helper
            load_image devcheck
            load_image apple-check
            require_online_complete
            return 0
            ;;
        --debian-systemd-smoke-image)
            [ "$#" -eq 1 ] || die "--debian-systemd-smoke-image takes no arguments"
            fetch_debian_systemd_smoke_image
            return 0
            ;;
        '') ;;
        *) die "usage: scripts/online-fetch.sh [--verifier-vm-inputs|--fixed-archives|--rust-test-inputs|--flutter-inputs|--flutter-test-inputs|--flutter-peer-inputs|--android-build-inputs|--vcpkg-distfiles|--wix-nuget-packages|--windows-check-inputs|--windows-golden-inputs|--next-rust|--windows-evaluation-media|--maintenance-discover-android-emulator-inputs|--maintenance-discover-rust-android-x86-input|--maintenance-stage-android-emulator-inputs|--maintenance-stage-rust-android-x86-input|--build-ROLE-image|--devcheck-image|--apple-check-image|--maintenance-print-online-closure|--maintenance-print-cargo-vendor-candidate|--maintenance-write-online-closure|--verify-offline-inputs|--debian-systemd-smoke-image]" ;;
    esac
    log "online-fetch: materializing the SHA-256-verified ./online/inputs cache (R-B10)"
    load_image deb-builder
    load_image android-builder
    load_image win-helper
    load_image devcheck
    load_image apple-check
    stage_fixed_archives
    vendor_cargo
    verify_online_glob_cardinality
    build_frb_codegen
    stage_pub_cache
    stage_vcpkg_distfiles
    stage_android_ndk
    stage_cargo_ndk
    stage_android_sdk
    stage_windows_check_inputs
    stage_windows_golden_inputs
    stage_windows_engine
    stage_flutter_pub_cache
    stage_windows_wix_nuget
    verify_online_pinned_archives
    require_online_complete
    log "online-fetch complete — ./online/inputs equals its pinned closure. Builds run --network=none."
}

main "$@"
