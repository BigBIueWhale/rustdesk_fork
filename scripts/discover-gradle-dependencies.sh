#!/usr/bin/env bash
# Build the Android application once with network access, to learn which files Gradle needs.
#
# Gradle refuses every file that flutter/android/gradle/verification-metadata.xml does not list, so
# after a version change that file must be regenerated first. This build reports unlisted files instead
# of refusing them, so it runs code that nobody has authenticated yet. It therefore runs only in a
# container of the acquisition VM, and nothing of it is kept: authenticate-gradle-dependencies.py
# checks the cache files in a second container and publishes only their list.
set -euo pipefail
umask 077
source /authority/pins.env
readonly WORK=/work NDK_REVISION=28.2.13676358
[ "$(id -u)" -ne 0 ] && [ -z "$(ls -A "$WORK")" ] \
    || { echo 'Gradle discovery requires an ordinary user and an empty work directory' >&2; exit 1; }
export HOME=$WORK/home TMPDIR=$WORK/tmp CARGO_HOME=$WORK/cargo GRADLE_USER_HOME=$WORK/gradle-home
export ANDROID_PREFS_ROOT=$WORK/android-preferences
readonly TOOLCHAIN=$WORK/toolchain SDK=$WORK/android-sdk SOURCE=$WORK/source
mkdir "$HOME" "$TMPDIR" "$CARGO_HOME" "$GRADLE_USER_HOME" "$ANDROID_PREFS_ROOT" \
    "$ANDROID_PREFS_ROOT/.android" "$TOOLCHAIN"

rust=rust-$RUST_VERSION.0-x86_64-unknown-linux-gnu
llvm=clang+llvm-$LLVM_VERSION-x86_64-linux-gnu-ubuntu-18.04
tar -C "$TOOLCHAIN" -xf /inputs/rust.tar.xz "$rust/install.sh" "$rust/components" \
    "$rust/rust-installer-version" "$rust/rustc" "$rust/cargo" \
    "$rust/rust-std-x86_64-unknown-linux-gnu" "$rust/rustfmt-preview"
"$TOOLCHAIN/$rust/install.sh" --prefix="$TOOLCHAIN/rust" --disable-ldconfig \
    --components=rustc,cargo,rust-std-x86_64-unknown-linux-gnu,rustfmt-preview >/dev/null
rm -rf -- "${TOOLCHAIN:?}/$rust"
tar -C "$TOOLCHAIN" --exclude=flutter/.pub-preload-cache --exclude=flutter/bin/cache/flutter_web_sdk \
    -xf /inputs/flutter.tar.xz
tar -C "$TOOLCHAIN" -xf /inputs/llvm.tar.xz "$llvm/lib/libclang.so" "$llvm/lib/libclang.so.15" \
    "$llvm/lib/libclang.so.$LLVM_VERSION" "$llvm/lib/clang/$LLVM_VERSION/include"

# The SDK packages that this toolchain needs, and no others, so that a missing one shows up here.
cp -a /sdk/. "$SDK"
chmod -R u+w "$SDK"
rm -rf -- "$SDK/build-tools" "$SDK/platforms/android-32"
mkdir "$SDK/build-tools" "$SDK/ndk"
# Without the pinned NDK in this place, Flutter configures a CMake build to make Gradle download one.
ln -s /online/android-ndk "$SDK/ndk/$NDK_REVISION"
grep -Fxq "Pkg.Revision = $NDK_REVISION" "$SDK/ndk/$NDK_REVISION/source.properties"
# Keep long build output out of the run's bounded result, but show the end of it on failure.
logged() { # NAME COMMAND...
    local log=$WORK/$1.log
    shift
    "$@" >"$log" 2>&1 || { tail -n 200 "$log" >&2; return 1; }
}
add_package() { # ARCHIVE SIZE SHA256 ROOT_DIRECTORY DESTINATION
    curl --disable --proto '=https' --tlsv1.2 --fail --silent --show-error --max-redirs 0 --max-time 300 \
        --max-filesize "$2" --output "$TMPDIR/$1" "https://dl.google.com/android/repository/$1"
    printf '%s  %s\n' "$3" "$TMPDIR/$1" | sha256sum --check --status
    /usr/bin/python3 -I -S - "$TMPDIR/$1" "$4" "$SDK/$5" <<'PY'
import pathlib, stat, sys, zipfile
archive, root, destination = sys.argv[1], sys.argv[2] + '/', pathlib.Path(sys.argv[3])
with zipfile.ZipFile(archive) as source:
    for entry in source.infolist():
        name = entry.filename
        mode = entry.external_attr >> 16
        if (not name.startswith(root) or '..' in name.split('/')
                or stat.S_IFMT(mode) not in (0, stat.S_IFREG, stat.S_IFDIR)):
            raise SystemExit('unexpected SDK archive entry: ' + name)
        target = destination / name[len(root):]
        if entry.is_dir():
            target.mkdir(parents=True, exist_ok=True)
            continue
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(source.read(entry))
        target.chmod(0o700 if mode & 0o111 else 0o600)
PY
    rm -- "$TMPDIR/$1"
}
add_package build-tools_r35_linux.zip "$SIZE_ANDROID_CANDIDATE_BUILD_TOOLS" \
    "$SHA256_ANDROID_CANDIDATE_BUILD_TOOLS" android-15 "build-tools/$ANDROID_CANDIDATE_BUILD_TOOLS"
add_package platform-36_r02.zip "$SIZE_ANDROID_PLATFORM_36" "$SHA256_ANDROID_PLATFORM_36" \
    android-36 platforms/android-36
export ANDROID_HOME=$SDK ANDROID_SDK_ROOT=$SDK

cp -a /source "$SOURCE"
chmod -R u+rwX "$SOURCE"
# The committed Gradle files move to these versions together with the builders.
/usr/bin/python3 -I -S - "$SOURCE/flutter/android" "$ANDROID_CANDIDATE_GRADLE_VERSION" \
    "$SHA256_ANDROID_CANDIDATE_GRADLE_BIN" "$ANDROID_CANDIDATE_AGP_VERSION" \
    "$ANDROID_CANDIDATE_KOTLIN_VERSION" "$NDK_REVISION" <<'PY'
import pathlib, re, sys
root, gradle, digest, agp, kotlin, ndk = pathlib.Path(sys.argv[1]), *sys.argv[2:]
for name, changes in {
    'gradle/wrapper/gradle-wrapper.properties': (
        (r'gradle-[0-9.]+-(all|bin)\.zip', f'gradle-{gradle}-bin.zip'),
        (r'distributionSha256Sum=[0-9a-f]{64}', f'distributionSha256Sum={digest}')),
    'settings.gradle': (
        (r'("com\.android\.application" version )"[0-9.]+"', rf'\1"{agp}"'),
        (r'("org\.jetbrains\.kotlin\.android" version )"[0-9.]+"', rf'\1"{kotlin}"'),
        # The project refuses any mode but strict. This copy must see the lenient mode take effect.
        (r'(DependencyVerificationMode)\.STRICT', r'\1.LENIENT')),
    'app/build.gradle': (
        (r'strictly\("[0-9.]+"\)', f'strictly("{kotlin}")'),
        (r'(compileSdkVersion [0-9]+\n)', rf'\1    ndkVersion "{ndk}"\n')),
}.items():
    path = root / name
    text = path.read_text()
    for pattern, replacement in changes:
        text, count = re.subn(pattern, replacement, text)
        if count != 1:
            raise SystemExit(f'{name}: {pattern} matches {count} times')
    path.write_text(text)
PY
{
    printf '[net]\noffline = true\n'
    sed 's#directory = .*#directory = "/online/cargo-vendor"#' /online/cargo-vendor-config.toml
} >"$CARGO_HOME/config.toml"
mkdir "$WORK/shim"
cp "$SOURCE/scripts/flutter-offline-shim.sh" "$WORK/shim/flutter"
chmod 0500 "$WORK/shim/flutter"
export REAL_FLUTTER=$TOOLCHAIN/flutter/bin/flutter LIBCLANG_PATH=$TOOLCHAIN/$llvm/lib
export PATH=$WORK/shim:$TOOLCHAIN/rust/bin:$TOOLCHAIN/flutter/bin:$TOOLCHAIN/flutter/bin/cache/dart-sdk/bin:/online/frb-tool/bin:$PATH
export PUB_CACHE=/online/pub-cache PUB_HOSTED_URL=https://pub.dev CI=true
export FLUTTER_SUPPRESS_ANALYTICS=true DART_SUPPRESS_ANALYTICS=true
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=$HOME/.gitconfig
git config --global --add safe.directory '*'

(cd "$TOOLCHAIN/flutter/packages/flutter_tools" && dart pub get --offline --enforce-lockfile)
"$SOURCE/scripts/finalize-flutter-tools-offline.sh" "$TOOLCHAIN/flutter" "$NEXT_FLUTTER_VERSION" \
    "$SHA256_FLUTTER_PRESENTATION_CANDIDATE_TOOLS_LOCK"
cd "$SOURCE"
(cd flutter && "$REAL_FLUTTER" pub get --offline --enforce-lockfile)
flutter_rust_bridge_codegen --rust-input ./src/flutter_ffi.rs \
    --dart-output ./flutter/lib/generated_bridge.dart --llvm-path "$TOOLCHAIN/$llvm" \
    --llvm-compiler-opts="-I$TOOLCHAIN/$llvm/lib/clang/$LLVM_VERSION/include" >"$WORK/codegen.log" 2>&1 \
    || { tail -n 80 "$WORK/codegen.log" >&2; exit 1; }
! grep -Fq '[SEVERE]' "$WORK/codegen.log" || { tail -n 80 "$WORK/codegen.log" >&2; exit 1; }
rm -rf -- "${TOOLCHAIN:?}/$llvm"

printf 'org.gradle.dependency.verification=lenient\n' >"$GRADLE_USER_HOME/gradle.properties"
cd flutter
# No native library is present: which files Gradle resolves does not depend on it.
logged application flutter build apk --release --target-platform android-arm64 --split-per-abi
# Flutter copies assets with the read-only mode of the Pub cache and cannot replace them in the next build.
chmod -R u+w build
# The runtime test application and its test package resolve the x86_64 engine and test libraries.
(cd android && logged test-application ./gradlew --no-daemon -Ptarget-platform=android-x64 \
    "-Pflutter.androidSdkRoot=$SDK" "-Pflutter.installedNdkVersions=$NDK_REVISION" \
    :app:assembleRelease :app:assembleReleaseAndroidTest)
printf 'GRADLE_DISCOVERY_BUILD=pass flutter=%s gradle=%s agp=%s kotlin=%s files=%s\n' \
    "$NEXT_FLUTTER_VERSION" "$ANDROID_CANDIDATE_GRADLE_VERSION" "$ANDROID_CANDIDATE_AGP_VERSION" \
    "$ANDROID_CANDIDATE_KOTLIN_VERSION" \
    "$(find "$GRADLE_USER_HOME/caches/modules-2/files-2.1" -type f | wc -l)"
