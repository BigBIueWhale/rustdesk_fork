#!/usr/bin/env bash
# Make an Android SDK directory out of links to the read-only pinned SDK and NDK.
#
# Gradle finds an NDK only inside the SDK directory, and Flutter downloads one when it is not there.
# The pinned SDK tree holds exactly its packages, so the NDK joins it here.
set -euo pipefail
[ "$#" -eq 3 ] || { echo 'usage: link-android-sdk.sh SDK NDK DESTINATION' >&2; exit 1; }
readonly SDK=$1 NDK=$2 DESTINATION=$3
REPO=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
readonly REPO
source "$REPO/scripts/pins.env"
grep -Fxq "Pkg.Revision = $ANDROID_NDK_REVISION" "$NDK/source.properties" \
    || { echo "the NDK is not revision $ANDROID_NDK_REVISION: $NDK" >&2; exit 1; }
grep -Fxq "    ndkVersion \"$ANDROID_NDK_REVISION\"" "$REPO/flutter/android/app/build.gradle" \
    || { echo "build.gradle does not name NDK revision $ANDROID_NDK_REVISION" >&2; exit 1; }
mkdir -m 0700 -- "$DESTINATION" "$DESTINATION/ndk"
for package in "$SDK"/*; do
    [ -d "$package" ] && [ ! -L "$package" ] \
        || { echo "unexpected entry in the Android SDK: $package" >&2; exit 1; }
    ln -s -- "$package" "$DESTINATION/${package##*/}"
done
ln -s -- "$NDK" "$DESTINATION/ndk/$ANDROID_NDK_REVISION"
