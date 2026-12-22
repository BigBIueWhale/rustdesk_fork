#!/usr/bin/env bash
# An app of our Kotlin class for the storage key and the cases that try it: build-android-storage-key-test.sh DOWNLOADS APK
# DOWNLOADS is what scripts/fetch-android-inputs has stored. test-android-storage-key.sh runs the app in an emulator.
set -euo pipefail
source=$(cd "$(dirname "$0")/.." && pwd) downloads=$1 result=$2
source "$source/scripts/pins.env"
work=$(mktemp -d)
check() { echo "$2  $1" | sha256sum --check --quiet; }
unpack() { check "$downloads/$1" "$2"; unzip -q "$downloads/$1" -d "$work"; }
library() {
    local path="$downloads/maven/org/jetbrains/$1/$2/${1##*/}-$2.jar"
    check "$path" "$3"; printf '%s' "$path"
}
unpack build-tools_r35_linux.zip "$SHA256_ANDROID_BUILD_TOOLS_35_0_0"
unpack platform-34-ext7_r03.zip "$SHA256_ANDROID_PLATFORM_34"
tools=$work/android-15 android=$work/android-34/android.jar
stdlib=$(library kotlin/kotlin-stdlib "$ANDROID_KOTLIN_STDLIB_VERSION" "$SHA256_ANDROID_KOTLIN_STDLIB")
annotations=$(library annotations "$ANDROID_KOTLIN_COMPILER_ANNOTATIONS_VERSION" "$SHA256_ANDROID_KOTLIN_COMPILER_ANNOTATIONS")
compiler=$stdlib:$annotations
compiler+=:$(library kotlin/kotlin-compiler-embeddable "$ANDROID_KOTLIN_VERSION" "$SHA256_ANDROID_KOTLIN_COMPILER_EMBEDDABLE")
compiler+=:$(library kotlin/kotlin-script-runtime "$ANDROID_KOTLIN_VERSION" "$SHA256_ANDROID_KOTLIN_SCRIPT_RUNTIME")
compiler+=:$(library kotlin/kotlin-daemon-embeddable "$ANDROID_KOTLIN_VERSION" "$SHA256_ANDROID_KOTLIN_DAEMON_EMBEDDABLE")
compiler+=:$(library kotlin/kotlin-reflect "$ANDROID_KOTLIN_COMPILER_REFLECT_VERSION" "$SHA256_ANDROID_KOTLIN_REFLECT")
compiler+=:$(library kotlinx/kotlinx-coroutines-core-jvm "$ANDROID_KOTLIN_COMPILER_COROUTINES_VERSION" "$SHA256_ANDROID_KOTLIN_COMPILER_COROUTINES")

mkdir "$work/classes" "$work/dex"
java -Xmx512m -cp "$compiler" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -no-stdlib -no-reflect -jvm-target 1.8 \
    -classpath "$android:$stdlib:$annotations" -d "$work/classes" \
    "$source/flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/MobileAtRestStorageKey.kt"
javac -encoding UTF-8 -source 8 -target 8 -nowarn -classpath "$android:$stdlib:$work/classes" -d "$work/classes" \
    "$source/scripts/AndroidStorageKeyInstrumentation.java"
jar --create --file "$work/classes.jar" -C "$work/classes" .
# It complains at length about the metadata of a newer Kotlin, which nothing here reads.
"$tools/d8" --release --min-api 23 --lib "$android" --output "$work/dex" "$work/classes.jar" "$stdlib" >"$work/log" 2>&1 \
    || { cat "$work/log"; exit 1; }
cat >"$work/AndroidManifest.xml" <<'XML'
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="com.rustdesk.harness.storage">
  <uses-sdk android:minSdkVersion="23" android:targetSdkVersion="34" />
  <application android:label="Storage key probe" android:allowBackup="false" android:debuggable="true" />
  <instrumentation android:name="com.rustdesk.harness.storage.AndroidStorageKeyInstrumentation"
      android:targetPackage="com.rustdesk.harness.storage" />
</manifest>
XML
"$tools/aapt2" link -I "$android" --manifest "$work/AndroidManifest.xml" -o "$work/app.apk"
(cd "$work/dex"; python3 -I -c 'import zipfile; zipfile.ZipFile("../app.apk", "a").write("classes.dex")')
"$tools/zipalign" 4 "$work/app.apk" "$work/aligned.apk"
keytool -genkeypair -noprompt -alias probe -keyalg RSA -keysize 2048 -validity 2 -dname CN=Probe \
    -keystore "$work/key.p12" -storepass probe-only -keypass probe-only 2>/dev/null
"$tools/apksigner" sign --v4-signing-enabled false --ks "$work/key.p12" --ks-pass pass:probe-only --out "$result" "$work/aligned.apk"
