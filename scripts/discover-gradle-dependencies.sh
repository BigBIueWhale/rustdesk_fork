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
readonly WORK=/work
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

# The SDK, put together like in scripts/build, out of the archives that scripts/fetch-android-inputs has stored. Flutter downloads an
# NDK unless it lies in the SDK.
mkdir -p "$SDK/build-tools" "$SDK/platforms" "$SDK/ndk"
python3 -I -c '
import runpy
for name, (pin, place) in runpy.run_path("/source/scripts/fetch-android-inputs")["SDK"].items():
    print(name, pin, place)
' >"$WORK/packages"
while read -r name pin place; do
    echo "${!pin}  /android/$name" | sha256sum --check --quiet
    mkdir "$WORK/one"
    unzip -q "/android/$name" -d "$WORK/one"
    mv -T "$WORK/one"/* "$SDK/$place"
    rmdir "$WORK/one"
done <"$WORK/packages"
ln -s /online/android-ndk "$SDK/ndk/$ANDROID_NDK_REVISION"
export ANDROID_HOME=$SDK ANDROID_SDK_ROOT=$SDK
# Keep long build output out of the run's bounded result, but show the end of it on failure.
logged() { # NAME COMMAND...
    local log=$WORK/$1.log
    shift
    "$@" >"$log" 2>&1 || { tail -n 200 "$log" >&2; return 1; }
}
cp -a /source "$SOURCE"
chmod -R u+rwX "$SOURCE"
# The project refuses any mode but strict. This copy demands the lenient one, so that it must take effect.
[ "$(grep -o 'DependencyVerificationMode\.STRICT' "$SOURCE/flutter/android/settings.gradle" | wc -l)" = 1 ]
sed -i 's/DependencyVerificationMode\.STRICT/DependencyVerificationMode.LENIENT/' "$SOURCE/flutter/android/settings.gradle"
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
"$SOURCE/scripts/finalize-flutter-tools-offline.sh" "$TOOLCHAIN/flutter" "$FLUTTER_VERSION" \
    "$SHA256_FLUTTER_TOOLS_LOCK"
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
    "-Pflutter.androidSdkRoot=$SDK" "-Pflutter.installedNdkVersions=$ANDROID_NDK_REVISION" \
    :app:assembleRelease :app:assembleReleaseAndroidTest)
printf 'GRADLE_DISCOVERY_BUILD=pass flutter=%s gradle=%s agp=%s kotlin=%s files=%s\n' \
    "$FLUTTER_VERSION" "$ANDROID_GRADLE_WRAPPER" "$ANDROID_AGP_VERSION" \
    "$ANDROID_KOTLIN_VERSION" \
    "$(find "$GRADLE_USER_HOME/caches/modules-2/files-2.1" -type f | wc -l)"
