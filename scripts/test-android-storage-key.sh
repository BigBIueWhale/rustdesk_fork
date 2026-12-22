#!/usr/bin/env bash
# The key that protects the stored passwords of the Android app, in the real key store of Android 14:
#     test-android-storage-key.sh EMULATOR DOWNLOADS APK
# EMULATOR has the archives of the emulator and its system, DOWNLOADS is what scripts/fetch-android-inputs has stored, and
# APK comes from build-android-storage-key-test.sh. The emulator listens on ports, so this runs in a VM only.
set -euo pipefail
emulator=$1 downloads=$2 apk=$3
source "$(dirname "$0")/pins.env"
work=$(mktemp -d) package=com.rustdesk.harness.storage
sdk=$work/sdk
image=$sdk/system-images/android-34/default/x86_64
export HOME=$work/home ANDROID_HOME=$sdk ANDROID_SDK_ROOT=$sdk ANDROID_AVD_HOME=$work/avd QT_QPA_PLATFORM=offscreen

fail() {
    echo "storage key: $*" >&2
    tail -n 60 "$work/emulator.log" >&2 || true
    timeout 10 "$sdk/platform-tools/adb" logcat -d -t 100 '*:E' >&2 || true
    exit 1
}
unpack() {
    echo "$2  $1" | sha256sum --check --quiet
    python3 -I -c '
import os, sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as archive:
    for member in archive.infolist():
        path = archive.extract(member, sys.argv[2])
        if member.external_attr >> 16 & 0o111:
            os.chmod(path, 0o755)' "$1" "$3"
}
adb() { timeout 60 "$sdk/platform-tools/adb" -s emulator-5554 "$@"; }
property() { adb shell getprop "$1" 2>/dev/null | tr -d '\r' || true; }

mkdir -p "$HOME" "$sdk" "${image%/*}" "$ANDROID_AVD_HOME/phone.avd"
unpack "$emulator/emulator-linux_x64-$ANDROID_EMULATOR_ARCHIVE_BUILD.zip" "$SHA256_ANDROID_EMULATOR_LINUX_X64" "$sdk"
unpack "$emulator/x86_64-${ANDROID_EMULATOR_SYSTEM_IMAGE_API}_r$ANDROID_EMULATOR_SYSTEM_IMAGE_ARCHIVE_REVISION.zip" \
    "$SHA256_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64" "${image%/*}"
unpack "$downloads/platform-tools_r37.0.1-linux.zip" "$SHA256_ANDROID_PLATFORM_TOOLS_37_0_1" "$sdk"
printf 'path=%s\ntarget=android-34\n' "$ANDROID_AVD_HOME/phone.avd" >"$ANDROID_AVD_HOME/phone.ini"
cat >"$ANDROID_AVD_HOME/phone.avd/config.ini" <<END
abi.type=x86_64
disk.dataPartition.size=2G
hw.audioInput=no
hw.audioOutput=no
hw.cpu.arch=x86_64
hw.cpu.ncore=2
hw.gpu.enabled=yes
hw.gpu.mode=swiftshader
hw.lcd.density=240
hw.lcd.height=800
hw.lcd.width=480
hw.ramSize=2048
image.sysdir.1=$image/
tag.id=default
END

"$sdk/emulator/emulator" @phone -port 5554 -no-window -no-audio -no-boot-anim -no-snapshot -no-metrics -accel on \
    -gpu swiftshader >"$work/emulator.log" 2>&1 &
trap 'adb emu kill >/dev/null 2>&1 || true; wait' EXIT
until [ "$(property sys.boot_completed)" = 1 ]; do
    kill -0 $! 2>/dev/null || fail 'the emulator has ended'
    [ "$SECONDS" -lt 900 ] || fail 'Android has not started within 15 minutes'
    sleep 2
done
echo "storage key: Android $(property ro.build.version.release) has started after $SECONDS s"

adb install --no-streaming "$apk" || fail 'the app cannot be installed'
# Seven cases in one process, and then the key of the last one in another process.
for phase in cases:7 reload:1; do
    name=${phase%:*}
    adb exec-out am instrument -w -r -e phase "$name" "$package/$package.AndroidStorageKeyInstrumentation" \
        | tr -d '\r' >"$work/$name" || fail "$name: the app has crashed"
    grep -o 'ANDROID_STORAGE_KEY_.*' "$work/$name" || true
    grep -q "ANDROID_STORAGE_KEY_PHASE=$name cases=${phase#*:} failures=0 " "$work/$name" || fail "$name: a case has failed"
    adb shell am force-stop "$package"
done
id() { grep -o "$1=[0-9]*" "$work/$2" | head -n 1; }
[ "$(id uid cases)" = "$(id uid reload)" ] && [ "$(id pid cases)" != "$(id pid reload)" ] \
    || fail 'the key was not read by another process of the same app'
echo 'storage key: ok'
