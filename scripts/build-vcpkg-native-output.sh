#!/usr/bin/env bash
# One producer for the exact vcpkg consumer projections used by acquisition and
# reproducibility verification. The caller supplies only sealed inputs and one
# empty private output root.
set -euo pipefail
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
umask 077

fail() {
    printf 'vcpkg native producer: %s\n' "$*" >&2
    exit 1
}

[ "$(id -u)" -ne 0 ] || fail 'refuses root execution'
[ "$(id -g)" -ne 0 ] || fail 'refuses a root primary group'
[ "$#" -eq 1 ] || fail 'expected exactly one native-output kind'
[[ "${RUSTDESK_VCPKG_BASELINE:-}" =~ ^[0-9a-f]{40}$ ]] \
    || fail 'vcpkg baseline is absent or malformed'
[[ "${VCPKG_NATIVE_OUTPUT_KEY:-}" =~ ^[0-9a-f]{64}$ ]] \
    || fail 'vcpkg native output key is absent or malformed'
[[ "${LIBVPX_NATIVE_KEY:-}" =~ ^[0-9a-f]{64}$ ]] \
    || fail 'libvpx native key is absent or malformed'
[ "${RUSTDESK_VCPKG_DISTFILES_DIR:-}" = /online/vcpkg-distfiles ] \
    || fail 'vcpkg distfile authority differs'
for directory in /online /overlay /outputs/native; do
    [ -d "$directory" ] && [ ! -L "$directory" ] \
        || fail "required directory is absent or ambiguous: $directory"
done
[ -z "$(find /outputs/native -mindepth 1 -maxdepth 1 -print -quit)" ] \
    || fail 'private native output is not empty'
readonly VCPKG_ARCHIVE="/online/vcpkg-${RUSTDESK_VCPKG_BASELINE}.tar.gz"
[ -f "$VCPKG_ARCHIVE" ] && [ ! -L "$VCPKG_ARCHIVE" ] \
    || fail 'vcpkg source archive is absent or ambiguous'

readonly VCPKG_ROOT=/tmp/vcpkg
export HOME=/tmp/home
mkdir -p "$HOME" "$VCPKG_ROOT"
tar -C "$VCPKG_ROOT" --strip-components=1 -xzf "$VCPKG_ARCHIVE"
export VCPKG_DISABLE_METRICS=1
export VCPKG_BINARY_SOURCES=clear

readonly PORTS=(libsodium libvpx libyuv opus)
readonly LIBRARIES=(libopus.a libsodium.a libvpx.a libyuv.a)
readonly TRIPLET=$1
case "$TRIPLET" in
    x64-linux)
        export CC=/usr/bin/gcc-8 CXX=/usr/bin/g++-8
        ;;
    arm64-android|x64-android)
        export ANDROID_NDK_HOME=/online/android-ndk
        [ -d "$ANDROID_NDK_HOME/toolchains" ] && [ ! -L "$ANDROID_NDK_HOME" ] \
            || fail 'Android NDK authority is absent or ambiguous'
        [[ "${RUSTDESK_ANDROID_API:-}" =~ ^[1-9][0-9]$ ]] \
            || fail 'Android API level is absent or malformed'
        # vcpkg's triplet targets a newer API than the app links and supports. At that level,
        # libsodium would use getrandom, which older Android versions lack.
        readonly TRIPLET_FILE="$VCPKG_ROOT/triplets/$TRIPLET.cmake"
        sed -i "s/^set(VCPKG_CMAKE_SYSTEM_VERSION [0-9]*)\$/set(VCPKG_CMAKE_SYSTEM_VERSION $RUSTDESK_ANDROID_API)/" \
            "$TRIPLET_FILE"
        [ "$(grep -c VCPKG_CMAKE_SYSTEM_VERSION "$TRIPLET_FILE")" -eq 1 ] \
            && grep -qx "set(VCPKG_CMAKE_SYSTEM_VERSION $RUSTDESK_ANDROID_API)" "$TRIPLET_FILE" \
            || fail 'Android triplet API level is not the pinned one'
        ;;
    *) fail 'native-output kind is outside the closed supported set' ;;
esac

"$VCPKG_ROOT/bootstrap-vcpkg.sh" -disableMetrics >/dev/null
"$VCPKG_ROOT/vcpkg" install --triplet "$TRIPLET" --overlay-ports=/overlay \
    "${PORTS[@]}"
install -d -m 0700 /outputs/native/include /outputs/native/lib
# libsodium-sys carries its own bindings, so nothing reads the libsodium headers.
for header in libyuv libyuv.h opus vpx; do
    cp -a "$VCPKG_ROOT/installed/$TRIPLET/include/$header" /outputs/native/include/
done
for archive in "${LIBRARIES[@]}"; do
    cp -a "$VCPKG_ROOT/installed/$TRIPLET/lib/$archive" /outputs/native/lib/
done
printf '%s\n' "$VCPKG_NATIVE_OUTPUT_KEY" \
    > /outputs/native/.rustdesk-vcpkg-native-output-key-v1
printf '%s\n' "$LIBVPX_NATIVE_KEY" \
    > /outputs/native/.rustdesk-libvpx-native-key
