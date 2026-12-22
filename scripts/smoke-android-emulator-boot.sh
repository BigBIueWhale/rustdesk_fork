#!/usr/bin/env bash
set -euo pipefail
umask 077
export PATH=/usr/bin:/bin

fail() {
    printf 'Android emulator boot smoke: %s\n' "$*" >&2
    exit 1
}

[ "$#" -eq 4 ] || fail 'usage: smoke-android-emulator-boot.sh EMULATOR_ZIP SYSTEM_IMAGE_ZIP ADB WORK_ROOT'
readonly EMULATOR_ZIP=$1
readonly SYSTEM_IMAGE_ZIP=$2
readonly INPUT_ADB=$3
readonly WORK_ROOT=$4
readonly STORAGE_KEY_PROBE=${ANDROID_STORAGE_KEY_PROBE:-}
if [ -n "$STORAGE_KEY_PROBE" ]; then
    [ "$STORAGE_KEY_PROBE" = /storage-probe/storage-key-probe.apk ] \
        && [ -f "$STORAGE_KEY_PROBE" ] && [ ! -L "$STORAGE_KEY_PROBE" ] \
        && [ "$(stat -c '%u:%g:%a:%h' "$STORAGE_KEY_PROBE")" = 1000:1000:400:1 ] \
        && [ "$(stat -c %s "$STORAGE_KEY_PROBE")" -gt 0 ] \
        && [ "$(stat -c %s "$STORAGE_KEY_PROBE")" -lt 4194304 ] \
        || fail 'storage-key probe input authority differs'
fi
readonly SCRIPT_DIR="$(cd "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=scripts/pins.env
source "$SCRIPT_DIR/pins.env"

readonly RUN_UID="$(id -u)"
readonly RUN_GID="$(id -g)"
[ "$RUN_UID:$RUN_GID" = 1000:1000 ] \
    || fail 'the emulator workload requires numeric uid/gid 1000:1000'
timeout --signal=TERM --kill-after=2s 5s \
    python3 -I -S - "$VERIFIER_VM_KERNEL_RELEASE" <<'PY'
import fcntl
import os
import stat
import sys

if os.uname().release != sys.argv[1] or "rustdesk.verifier_vm=1" not in open("/proc/cmdline").read().split():
    raise SystemExit("Android KVM is outside the authenticated guest kernel")
descriptor = os.open("/dev/kvm", os.O_RDWR | os.O_NONBLOCK | os.O_NOFOLLOW | os.O_CLOEXEC)
try:
    device = os.fstat(descriptor)
    if (not stat.S_ISCHR(device.st_mode) or (device.st_uid, device.st_gid) != (0, 1000)
            or stat.S_IMODE(device.st_mode) != 0o660 or device.st_nlink != 1
            or device.st_rdev != os.makedev(10, 232)):
        raise SystemExit("Android KVM runtime device authority differs")
    if fcntl.ioctl(descriptor, 0xAE00, 0) != 12:
        raise SystemExit("Android KVM API version differs")
    vm = fcntl.ioctl(descriptor, 0xAE01, 0)
    os.close(vm)
finally:
    os.close(descriptor)
print("ANDROID_EMULATOR_KVM_API=pass scope=guest-virtual api=12 vm_create=closed uid=1000 gid=1000")
PY
[ "$WORK_ROOT" = /tmp/android-emulator-boot ] \
    || fail 'the emulator boot work root differs from the fixed private tmpfs path'
[ ! -e "$WORK_ROOT" ] && [ ! -L "$WORK_ROOT" ] \
    || fail 'the emulator work root is already occupied'

verify_regular_input() {
    local path=$1 mode=$2 size=$3 digest=$4 label=$5
    [ -f "$path" ] && [ ! -L "$path" ] \
        && [ "$(stat -c '%u:%g:%a:%h:%s' -- "$path")" = \
             "1000:1000:$mode:1:$size" ] \
        || fail "$label metadata differs"
    [ "$(sha256sum "$path" | awk '{ print $1 }')" = "$digest" ] \
        || fail "$label digest differs"
}

verify_regular_input \
    "$EMULATOR_ZIP" 400 "$SIZE_ANDROID_EMULATOR_LINUX_X64" \
    "$SHA256_ANDROID_EMULATOR_LINUX_X64" 'Android emulator archive'
verify_regular_input \
    "$SYSTEM_IMAGE_ZIP" 400 "$SIZE_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64" \
    "$SHA256_ANDROID_EMULATOR_SYSTEM_IMAGE_X86_64" 'Android system-image archive'
verify_regular_input \
    "$INPUT_ADB" 555 "$SIZE_ANDROID_PLATFORM_TOOLS_ADB_37_0_1" \
    "$SHA256_ANDROID_PLATFORM_TOOLS_ADB_37_0_1" 'Android adb executable'
mkdir -m 0700 -- "$WORK_ROOT"
readonly SDK_ROOT=$WORK_ROOT/sdk
readonly HOME_ROOT=$WORK_ROOT/home
readonly AVD_HOME=$HOME_ROOT/.android/avd
readonly SYSTEM_ROOT=$SDK_ROOT/system-images/android-34/default/x86_64
readonly EMULATOR=$SDK_ROOT/emulator/emulator
readonly ADB=$SDK_ROOT/platform-tools/adb
readonly EMULATOR_LOG=$WORK_ROOT/emulator.log
readonly ADB_LOG=$WORK_ROOT/adb.log
readonly FRAMEBUFFER=$WORK_ROOT/framebuffer.png
readonly ANDROID_FRAMEWORK_DIAGNOSTIC=$WORK_ROOT/android-framework.diagnostic
mkdir -m 0700 -p -- "$SDK_ROOT" "$HOME_ROOT" "$AVD_HOME" "$SYSTEM_ROOT" \
    "$SDK_ROOT/platform-tools"

# The archives are exact-hash inputs, but extraction still rejects every archive
# shape that could escape or alias the destination.  File modes are derived here,
# never trusted from ZIP metadata.
python3 -I -S - "$EMULATOR_ZIP" "$SDK_ROOT/emulator" emulator/ \
    "$SYSTEM_IMAGE_ZIP" "$SYSTEM_ROOT" x86_64/ <<'PY'
import os
import stat
import sys
import zipfile


def extract(archive: str, destination: str, required_root: str) -> None:
    seen = set()
    root = os.path.realpath(destination)
    with zipfile.ZipFile(archive) as zf:
        for member in zf.infolist():
            name = member.filename
            if not name.startswith(required_root):
                raise SystemExit(f"noncanonical ZIP root: {name!r}")
            relative = name[len(required_root):]
            if not relative:
                continue
            parts = relative.rstrip("/").split("/")
            if any(part in ("", ".", "..") for part in parts):
                raise SystemExit(f"unsafe ZIP path: {name!r}")
            normalized = "/".join(parts)
            if normalized in seen:
                raise SystemExit(f"duplicate ZIP path: {name!r}")
            seen.add(normalized)
            unix_mode = (member.external_attr >> 16) & 0xFFFF
            kind = stat.S_IFMT(unix_mode)
            is_directory = member.is_dir()
            if kind not in (0, stat.S_IFREG, stat.S_IFDIR):
                raise SystemExit(f"special ZIP member: {name!r}")
            if is_directory and kind == stat.S_IFREG:
                raise SystemExit(f"directory/file mode disagreement: {name!r}")
            if not is_directory and kind == stat.S_IFDIR:
                raise SystemExit(f"file/directory mode disagreement: {name!r}")
            target = os.path.join(root, *parts)
            parent = target if is_directory else os.path.dirname(target)
            os.makedirs(parent, mode=0o700, exist_ok=True)
            if os.path.commonpath((root, os.path.realpath(parent))) != root:
                raise SystemExit(f"ZIP path escaped destination: {name!r}")
            if is_directory:
                os.chmod(target, 0o700)
                continue
            descriptor = os.open(
                target,
                os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                0o500 if unix_mode & 0o111 else 0o400,
            )
            try:
                with zf.open(member, "r") as source, os.fdopen(descriptor, "wb") as sink:
                    descriptor = -1
                    while True:
                        chunk = source.read(1024 * 1024)
                        if not chunk:
                            break
                        sink.write(chunk)
            finally:
                if descriptor >= 0:
                    os.close(descriptor)


extract(sys.argv[1], sys.argv[2], sys.argv[3])
extract(sys.argv[4], sys.argv[5], sys.argv[6])
PY

install -m 0555 -- "$INPUT_ADB" "$ADB"
[ -x "$EMULATOR" ] && [ ! -L "$EMULATOR" ] \
    || fail 'the extracted emulator launcher is absent or ambiguous'
[ -f "$SYSTEM_ROOT/kernel-ranchu" ] && [ ! -L "$SYSTEM_ROOT/kernel-ranchu" ] \
    && [ -f "$SYSTEM_ROOT/system.img" ] && [ ! -L "$SYSTEM_ROOT/system.img" ] \
    && [ -f "$SYSTEM_ROOT/vendor.img" ] && [ ! -L "$SYSTEM_ROOT/vendor.img" ] \
    || fail 'the extracted Android system image is incomplete'

cat >"$AVD_HOME/rustdesk.ini" <<EOF
avd.ini.encoding=UTF-8
path=$AVD_HOME/rustdesk.avd
path.rel=avd/rustdesk.avd
target=android-34
EOF
mkdir -m 0700 -- "$AVD_HOME/rustdesk.avd"
cat >"$AVD_HOME/rustdesk.avd/config.ini" <<EOF
AvdId=rustdesk
PlayStore.enabled=false
abi.type=x86_64
avd.ini.displayname=RustDesk isolated Android 34
disk.dataPartition.size=2G
fastboot.forceColdBoot=yes
fastboot.forceFastBoot=no
hw.accelerometer=no
hw.arc=false
hw.audioInput=no
hw.audioOutput=no
hw.battery=yes
hw.camera.back=none
hw.camera.front=none
hw.cpu.arch=x86_64
hw.cpu.ncore=2
hw.dPad=no
hw.gps=no
hw.gpu.enabled=yes
hw.gpu.mode=swiftshader
hw.initialOrientation=portrait
hw.keyboard=yes
hw.lcd.density=240
hw.lcd.height=800
hw.lcd.width=480
hw.mainKeys=no
hw.ramSize=2048
hw.sensors.proximity=no
hw.trackBall=no
image.sysdir.1=$SYSTEM_ROOT/
runtime.network.latency=none
runtime.network.speed=full
showDeviceFrame=no
skin.dynamic=yes
skin.name=480x800
tag.display=Default
tag.id=default
target=android-34
vm.heapSize=256
EOF

export HOME=$HOME_ROOT
export ANDROID_HOME=$SDK_ROOT
export ANDROID_SDK_ROOT=$SDK_ROOT
export ANDROID_AVD_HOME=$AVD_HOME
export ADB_SERVER_SOCKET=tcp:localhost:5037
export QT_QPA_PLATFORM=offscreen
export LC_ALL=C
readonly SERIAL=emulator-5554
EMULATOR_PID=
ADB_PID=
ADB_STARTED=0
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

EMULATOR_START=
ADB_START=
is_exact_emulator_process() {
    [ -n "$EMULATOR_PID" ] && [ -n "$EMULATOR_START" ] \
        && [ -r "/proc/$EMULATOR_PID/stat" ] \
        && [ "$(process_start_time "$EMULATOR_PID" 2>/dev/null)" = \
             "$EMULATOR_START" ]
}

is_exact_adb_process() {
    [ -n "$ADB_PID" ] && [ -n "$ADB_START" ] \
        && [ -r "/proc/$ADB_PID/stat" ] \
        && [ "$(process_start_time "$ADB_PID" 2>/dev/null)" = "$ADB_START" ]
}

capture_android_framework_diagnostic() {
    [ "$ADB_STARTED" -eq 1 ] && is_exact_adb_process \
        && is_exact_emulator_process || return 1
    [ ! -e "$ANDROID_FRAMEWORK_DIAGNOSTIC" ] \
        && [ ! -L "$ANDROID_FRAMEWORK_DIAGNOSTIC" ] || return 1
    local status=0
    {
        printf 'ANDROID_FRAMEWORK_DIAGNOSTIC_BEGIN\n'
        printf 'Android framework diagnostic: source=events\n'
        timeout --signal=TERM --kill-after=2s 5s \
            "$ADB" -s "$SERIAL" logcat -d -b events -v brief \
            'am_anr:I' 'am_crash:I' '*:S' 2>&1 \
            | tail -c 16384 || status=$?
        printf '\nAndroid framework diagnostic: events_status=%s source=framework-logcat\n' "$status"
        status=0
        timeout --signal=TERM --kill-after=2s 5s \
            "$ADB" -s "$SERIAL" logcat -d -v threadtime \
            'ActivityManager:I' 'WindowManager:I' 'InputDispatcher:I' \
            'Watchdog:I' 'AndroidRuntime:E' '*:S' 2>&1 \
            | tail -c 32768 || status=$?
        printf '\nAndroid framework diagnostic: logcat_status=%s source=lastanr\n' "$status"
        status=0
        timeout --signal=TERM --kill-after=2s 5s \
            "$ADB" -s "$SERIAL" shell dumpsys activity lastanr 2>&1 \
            | head -c 32768 || status=$?
        printf '\nAndroid framework diagnostic: lastanr_status=%s source=cpuinfo\n' "$status"
        status=0
        timeout --signal=TERM --kill-after=2s 5s \
            "$ADB" -s "$SERIAL" shell dumpsys cpuinfo 2>&1 \
            | head -c 16384 || status=$?
        printf '\nAndroid framework diagnostic: cpuinfo_status=%s\n' "$status"
        printf 'ANDROID_FRAMEWORK_DIAGNOSTIC_END\n'
    } >"$ANDROID_FRAMEWORK_DIAGNOSTIC" 2>&1
    [ -f "$ANDROID_FRAMEWORK_DIAGNOSTIC" ] \
        && [ ! -L "$ANDROID_FRAMEWORK_DIAGNOSTIC" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$ANDROID_FRAMEWORK_DIAGNOSTIC")" = \
             1000:1000:600:1 ] \
        && [ "$(stat -c '%s' -- "$ANDROID_FRAMEWORK_DIAGNOSTIC")" -le 131072 ]
}

reprint_android_framework_diagnostic() {
    [ -f "$ANDROID_FRAMEWORK_DIAGNOSTIC" ] \
        && [ ! -L "$ANDROID_FRAMEWORK_DIAGNOSTIC" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$ANDROID_FRAMEWORK_DIAGNOSTIC")" = \
             1000:1000:600:1 ] \
        && [ "$(stat -c '%s' -- "$ANDROID_FRAMEWORK_DIAGNOSTIC")" -le 131072 ] \
        || return 1
    cat -- "$ANDROID_FRAMEWORK_DIAGNOSTIC" >&2
}


stop_emulator() {
    local status=0
    if [ "$ADB_STARTED" -eq 1 ]; then
        timeout --signal=TERM --kill-after=2s 10s \
            "$ADB" -s "$SERIAL" emu kill >/dev/null 2>&1 || true
    fi
    if is_exact_emulator_process; then
        for _ in $(seq 1 100); do
            is_exact_emulator_process || break
            sleep 0.1
        done
    fi
    if is_exact_emulator_process; then
        kill -TERM "$EMULATOR_PID" 2>/dev/null || status=1
        for _ in $(seq 1 100); do
            is_exact_emulator_process || break
            sleep 0.1
        done
    fi
    if is_exact_emulator_process; then
        kill -KILL "$EMULATOR_PID" 2>/dev/null || status=1
    fi
    if [ -n "$EMULATOR_PID" ]; then
        wait "$EMULATOR_PID" 2>/dev/null || true
        EMULATOR_PID=
        EMULATOR_START=
    fi
    if [ "$ADB_STARTED" -eq 1 ]; then
        timeout --signal=TERM --kill-after=2s 10s \
            "$ADB" kill-server >/dev/null 2>&1 || status=1
        ADB_STARTED=0
    fi
    if is_exact_adb_process; then
        for _ in $(seq 1 100); do
            is_exact_adb_process || break
            sleep 0.1
        done
    fi
    if is_exact_adb_process; then
        kill -TERM "$ADB_PID" 2>/dev/null || status=1
        for _ in $(seq 1 50); do
            is_exact_adb_process || break
            sleep 0.1
        done
    fi
    if is_exact_adb_process; then
        kill -KILL "$ADB_PID" 2>/dev/null || status=1
    fi
    if [ -n "$ADB_PID" ]; then
        wait "$ADB_PID" 2>/dev/null || true
        ADB_PID=
        ADB_START=
    fi
    return "$status"
}

cleanup() {
    local status=$? cleanup_status=0
    trap - EXIT HUP INT TERM
    if [ "$status" -ne 0 ]; then
        if [ ! -e "$ANDROID_FRAMEWORK_DIAGNOSTIC" ] \
           && [ ! -L "$ANDROID_FRAMEWORK_DIAGNOSTIC" ]; then
            capture_android_framework_diagnostic || true
        fi
    fi
    stop_emulator || cleanup_status=1
    if [ "$status" -ne 0 ]; then
        tail -n 160 "$EMULATOR_LOG" >&2 2>/dev/null || true
        tail -n 80 "$ADB_LOG" >&2 2>/dev/null || true
        reprint_android_framework_diagnostic || true
    fi
    [ "$cleanup_status" -eq 0 ] || [ "$status" -ne 0 ] || status=1
    exit "$status"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM


"$ADB" server nodaemon >"$ADB_LOG" 2>&1 &
ADB_PID=$!
ADB_START="$(process_start_time "$ADB_PID")" \
    || fail 'cannot bind the adb-server process generation'
[[ "$ADB_START" =~ ^[1-9][0-9]*$ ]] \
    || fail 'the adb-server process start time is malformed'
ADB_STARTED=1
adb_ready=0
for _ in $(seq 1 100); do
    if is_exact_adb_process \
       && timeout --signal=TERM --kill-after=2s 5s "$ADB" devices >/dev/null 2>&1; then
        adb_ready=1
        break
    fi
    is_exact_adb_process || break
    sleep 0.1
done
[ "$adb_ready" -eq 1 ] || fail 'the private loopback adb server did not become ready'
"$EMULATOR" @rustdesk \
    -port 5554 \
    -no-window \
    -no-audio \
    -no-boot-anim \
    -no-snapshot \
    -no-snapstorage \
    -no-metrics \
    -wipe-data \
    -accel on \
    -gpu swiftshader \
    >"$EMULATOR_LOG" 2>&1 &
EMULATOR_PID=$!
EMULATOR_START="$(process_start_time "$EMULATOR_PID")" \
    || fail 'cannot bind the emulator process generation'
[[ "$EMULATOR_START" =~ ^[1-9][0-9]*$ ]] \
    || fail 'the emulator process start time is malformed'
timeout --signal=TERM --kill-after=2s 22s \
    python3 -I -S - "$EMULATOR_PID" "$EMULATOR_START" \
        "$SDK_ROOT/emulator/qemu/linux-x86_64/qemu-system-x86_64-headless" <<'PY'
import os
import sys
import time

pid, expected_start, executable = sys.argv[1:]
root = f"/proc/{pid}"
deadline = time.monotonic() + 20
observed_executable = ""
kvm_targets = []
while time.monotonic() < deadline:
    with open(f"{root}/stat") as source:
        process = source.read().rsplit(")", 1)[1].split()
    if process[19] != expected_start or process[0] == "Z":
        raise SystemExit("Android KVM emulator generation retired or changed")
    observed_executable = os.readlink(f"{root}/exe")
    if observed_executable == executable:
        targets = []
        for name in os.listdir(f"{root}/fd"):
            try:
                targets.append(os.readlink(f"{root}/fd/{name}"))
            except FileNotFoundError:
                continue
        kvm_targets = sorted(target for target in targets if target.startswith("anon_inode:kvm-"))
        if (targets.count("anon_inode:kvm-vm") == 1
                and targets.count("anon_inode:kvm-vcpu:0") == 1
                and targets.count("anon_inode:kvm-vcpu:1") == 1
                and sum(target.startswith("anon_inode:kvm-vcpu:") for target in targets) == 2):
            with open(f"{root}/stat") as source:
                after = source.read().rsplit(")", 1)[1].split()
            if (after[19] != expected_start or after[0] == "Z"
                    or os.readlink(f"{root}/exe") != executable):
                raise SystemExit("Android KVM emulator generation changed during observation")
            print("ANDROID_EMULATOR_KVM_EXECUTION=pass backend=kvm scope=nested-guest vm_fds=1 vcpu_fds=2")
            break
    time.sleep(0.05)
else:
    raise SystemExit("Android emulator did not retain exactly one KVM VM and two vCPUs: "
                     f"executable={observed_executable!r} kvm_descriptors={kvm_targets!r}")
PY


boot_ready=0
for _ in $(seq 1 3600); do
    is_exact_emulator_process \
        || fail 'the Android emulator exited before framework readiness'
    sys_boot="$(timeout --signal=TERM --kill-after=2s 10s \
        "$ADB" -s "$SERIAL" shell getprop sys.boot_completed 2>/dev/null \
        | tr -d '\r' || true)"
    dev_boot="$(timeout --signal=TERM --kill-after=2s 10s \
        "$ADB" -s "$SERIAL" shell getprop dev.bootcomplete 2>/dev/null \
        | tr -d '\r' || true)"
    bootanim="$(timeout --signal=TERM --kill-after=2s 10s \
        "$ADB" -s "$SERIAL" shell getprop init.svc.bootanim 2>/dev/null \
        | tr -d '\r' || true)"
    if [ "$sys_boot:$dev_boot:$bootanim" = 1:1:stopped ]; then
        boot_ready=1
        break
    fi
    sleep 1
done
[ "$boot_ready" -eq 1 ] || fail 'Android framework readiness exceeded 3600 seconds'

adb_shell_value() {
    timeout --signal=TERM --kill-after=2s 10s \
        "$ADB" -s "$SERIAL" shell "$@" | tr -d '\r'
}

readonly UI_XML=$WORK_ROOT/window.xml

capture_ui_hierarchy() {
    local detail=${1:-compressed} health=
    [ ! -e "$ANDROID_FRAMEWORK_DIAGNOSTIC" ] \
        && [ ! -L "$ANDROID_FRAMEWORK_DIAGNOSTIC" ] || return 1
    local -a dump_args=(shell uiautomator dump)
    case "$detail" in
        compressed) dump_args+=(--compressed) ;;
        complete) ;;
        *) return 1 ;;
    esac
    dump_args+=(/data/local/tmp/rustdesk-window.xml)
    rm -f -- "$UI_XML"
    timeout --signal=TERM --kill-after=2s 20s \
        "$ADB" -s "$SERIAL" "${dump_args[@]}" >/dev/null \
        || return 1
    timeout --signal=TERM --kill-after=2s 20s \
        "$ADB" -s "$SERIAL" exec-out cat \
        /data/local/tmp/rustdesk-window.xml >"$UI_XML" \
        || return 1
    timeout --signal=TERM --kill-after=2s 10s \
        "$ADB" -s "$SERIAL" shell rm -f \
        /data/local/tmp/rustdesk-window.xml >/dev/null \
        || return 1
    [ -f "$UI_XML" ] && [ ! -L "$UI_XML" ] \
        && [ "$(stat -c '%u:%g:%a:%h' -- "$UI_XML")" = 1000:1000:600:1 ] \
        && [ "$(stat -c '%s' -- "$UI_XML")" -gt 0 ] \
        && [ "$(stat -c '%s' -- "$UI_XML")" -le 1048576 ] || return 1
    health="$(python3 -I -S - "$UI_XML" <<'PY'
import sys
import xml.etree.ElementTree as ET

nodes = list(ET.parse(sys.argv[1]).getroot().iter("node"))
resources = {node.get("resource-id") for node in nodes}
titles = {node.get("text") for node in nodes}
anr = {"android:id/aerr_wait", "android:id/aerr_close"} <= resources or bool(
    {"System UI isn't responding", "Process system isn't responding"} & titles
)
print("anr" if anr else "clear")
PY
    )" || return 1
    case "$health" in
        clear) return 0 ;;
        anr)
            capture_android_framework_diagnostic || true
            printf 'Android emulator boot smoke: observed Android ANR; dialog preserved, runtime refused\n' >&2
            return 1
            ;;
        *) return 1 ;;
    esac
}

readonly API="$(adb_shell_value getprop ro.build.version.sdk)"
readonly ABI="$(adb_shell_value getprop ro.product.cpu.abi)"
readonly SELINUX="$(adb_shell_value getenforce)"
[ "$API" = 34 ] || fail "booted Android API differs: $API"
[ "$ABI" = x86_64 ] || fail "booted Android ABI differs: $ABI"
[ "$SELINUX" = Enforcing ] || fail "booted Android SELinux mode differs: $SELINUX"

renderer_line="$(
    timeout --signal=TERM --kill-after=2s 20s \
        "$ADB" -s "$SERIAL" shell dumpsys SurfaceFlinger 2>/dev/null \
        | tr -d '\r' \
        | awk '
            /^[[:space:]]*GLES:/ && renderer == "" {
                sub(/^[[:space:]]*/, "")
                renderer = $0
            }
            END {
                if (renderer == "") exit 1
                print renderer
            }
        '
)" || fail 'cannot observe the Android SurfaceFlinger GLES renderer'
[ "${#renderer_line}" -le 4096 ] \
    || fail 'the Android SurfaceFlinger GLES renderer description exceeds 4 KiB'
case "$renderer_line" in
    *SwiftShader*) ;;
    *) fail "the Android renderer is not SwiftShader: $renderer_line" ;;
esac
renderer_angle=absent
case "$renderer_line" in
    *ANGLE*) renderer_angle=present ;;
esac
renderer_sha256="$(printf '%s' "$renderer_line" | sha256sum | awk '{ print $1 }')"
[[ "$renderer_sha256" =~ ^[0-9a-f]{64}$ ]] \
    || fail 'the Android renderer description digest is malformed'
readonly renderer_line renderer_angle renderer_sha256
printf 'ANDROID_EMULATOR_RENDERER=pass requested=swiftshader observed=swiftshader angle=%s gles_sha256=%s\n' \
    "$renderer_angle" "$renderer_sha256"




capture_ui_hierarchy complete \
    || fail 'the booted Android framework UI is unavailable or has an ANR'

if [ -n "$STORAGE_KEY_PROBE" ]; then
    probe_sha256="$(sha256sum "$STORAGE_KEY_PROBE" | cut -d ' ' -f 1)"
    probe_package=com.rustdesk.harness.storage
    probe_runner=$probe_package/com.rustdesk.harness.storage.AndroidStorageKeyInstrumentation
    [ -z "$(timeout 10s "$ADB" -s "$SERIAL" shell pm list packages "$probe_package")" ] \
        || fail 'storage-key probe package already exists'
    timeout 30s "$ADB" -s "$SERIAL" install --no-streaming "$STORAGE_KEY_PROBE" \
        >"$WORK_ROOT/storage-key-install.out" \
        || fail 'storage-key probe installation failed'
    [ "$(stat -c %s "$WORK_ROOT/storage-key-install.out")" -le 4096 ] \
        && [ "$(tr -d '\r' <"$WORK_ROOT/storage-key-install.out" | grep -Fxc Success)" -eq 1 ] \
        && [ "$(timeout 10s "$ADB" -s "$SERIAL" shell pm list packages "$probe_package" | tr -d '\r')" = "package:$probe_package" ] \
        || fail 'storage-key probe installation result differs'
    timeout --signal=TERM --kill-after=2s 60s "$ADB" -s "$SERIAL" exec-out \
        am instrument -w -r -e phase cases "$probe_runner" >"$WORK_ROOT/storage-key-cases.out" \
        || fail 'storage-key cases command failed'
    [ "$(stat -c %s "$WORK_ROOT/storage-key-cases.out")" -le 16384 ] || fail 'storage-key case output exceeds bound'
    grep 'ANDROID_STORAGE_KEY_' "$WORK_ROOT/storage-key-cases.out"
    if ! python3 -I -S - "$WORK_ROOT/storage-key-cases.out" <<'PY'
import sys
from pathlib import Path
assert Path(sys.argv[1]).read_text().splitlines().count('INSTRUMENTATION_CODE: -1')==1
PY
    then
        timeout 20s "$ADB" -s "$SERIAL" uninstall "$probe_package" || fail 'failed-probe uninstall failed'
        fail 'storage-key preservation or valid-creation case failed'
    fi
    timeout 10s "$ADB" -s "$SERIAL" shell am force-stop "$probe_package" \
        || fail 'cannot retire the first storage-key probe process'
    timeout --signal=TERM --kill-after=2s 30s "$ADB" -s "$SERIAL" exec-out \
        am instrument -w -r -e phase reload "$probe_runner" >"$WORK_ROOT/storage-key-reload.out" \
        || fail 'storage-key reload command failed'
    [ "$(stat -c %s "$WORK_ROOT/storage-key-reload.out")" -le 16384 ] || fail 'storage-key reload output exceeds bound'
    grep 'ANDROID_STORAGE_KEY_' "$WORK_ROOT/storage-key-reload.out"
    python3 -I -S - "$WORK_ROOT/storage-key-cases.out" "$WORK_ROOT/storage-key-reload.out" <<'PY'
import re,sys
from pathlib import Path
expected={
 'partial_ciphertext','partial_iv','envelope_missing_key','occupied_rsa_alias',
 'denied_decrypt_preserves_key','corrupt_envelope_preserves_authority','fresh_create_and_warm_reload'}
identities=[]
for p,phase,names in zip(sys.argv[1:],('cases','reload'),(expected,{'new_process_reload'})):
 text=Path(p).read_text();assert len(text)<16384
 assert text.count('INSTRUMENTATION_CODE: -1')==1
 observed=re.findall(r'ANDROID_STORAGE_KEY_CASE=pass name=([a-z_]+)',text)
 assert set(observed)==names and len(observed)==len(names)
 assert 'ANDROID_STORAGE_KEY_CASE=fail' not in text and 'ANDROID_STORAGE_KEY_FATAL=' not in text
 match=re.findall(r'ANDROID_STORAGE_KEY_PHASE='+phase+r' cases=([0-9]+) failures=0 uid=([0-9]+) pid=([0-9]+)',text)
 assert len(match)==1 and int(match[0][0])==len(names) and int(match[0][1])>=10000
 identities.append((int(match[0][1]),int(match[0][2])))
assert identities[0][0]==identities[1][0] and identities[0][1]!=identities[1][1]
PY
    timeout 10s "$ADB" -s "$SERIAL" shell am force-stop "$probe_package" \
        || fail 'cannot retire the second storage-key probe process'
    [ "$(timeout 20s "$ADB" -s "$SERIAL" uninstall "$probe_package" | tr -d '\r')" = Success ] \
        || fail 'storage-key probe uninstall failed'
    [ -z "$(timeout 10s "$ADB" -s "$SERIAL" shell pm list packages "$probe_package")" ] \
        || fail 'storage-key probe package remains installed'
    [ "$probe_sha256" = "$(sha256sum "$STORAGE_KEY_PROBE" | cut -d ' ' -f 1)" ] || fail 'storage-key APK changed'
    printf 'ANDROID_STORAGE_KEY_NATIVE=pass cases=8 processes=2 provider=AndroidKeyStore uid=application apk=source-bound cleanup=uninstalled\n'
fi

timeout --signal=TERM --kill-after=2s 20s \
    "$ADB" -s "$SERIAL" exec-out screencap -p >"$FRAMEBUFFER" \
    || fail 'cannot capture the booted Android framebuffer'
framebuffer_dimensions="$(python3 -I -S - "$FRAMEBUFFER" <<'PY'
import struct
import sys

with open(sys.argv[1], "rb") as stream:
    header = stream.read(24)
    remainder = stream.read(8 * 1024 * 1024 + 1)
if len(header) != 24 or header[:8] != b"\x89PNG\r\n\x1a\n":
    raise SystemExit("framebuffer is not a PNG")
if header[12:16] != b"IHDR":
    raise SystemExit("framebuffer PNG has no leading IHDR")
width, height = struct.unpack(">II", header[16:24])
if width < 320 or height < 320 or width > 4096 or height > 4096:
    raise SystemExit("framebuffer dimensions are outside the admitted range")
if not remainder or len(remainder) > 8 * 1024 * 1024:
    raise SystemExit("framebuffer PNG size is outside the admitted range")
print(f"{width}x{height}")
PY
)" || fail 'the booted Android framebuffer is structurally invalid'
case "$framebuffer_dimensions" in
    480x800|800x480) ;;
    *) fail "booted Android framebuffer dimensions differ: $framebuffer_dimensions" ;;
esac


stop_emulator || fail 'Android emulator or adb did not stop within the bounded teardown'
[ -z "$(find /proc -maxdepth 2 -path '*/comm' -readable -exec \
    awk '$0 == "qemu-system-x86" { print FILENAME }' {} + 2>/dev/null)" ] \
    || fail 'an Android emulator process survived bounded teardown'
printf 'ANDROID_EMULATOR_BOOT=pass emulator=%s api=%s abi=%s acceleration=kvm-nested gpu=swiftshader framebuffer=%s selinux=%s vm_network=none container_network=none cleanup=joined\n' \
    "$ANDROID_EMULATOR_VERSION" "$API" "$ABI" "$framebuffer_dimensions" "$SELINUX"
