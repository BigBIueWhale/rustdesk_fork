#!/bin/bash
# usage: build-native-libraries.sh x64-linux|arm64-android|x64-android|x64-windows-static INPUTS OUTPUT
#
# Builds the four C libraries that the application links, from the pinned source archives in INPUTS (online/inputs) and with the
# patches in res/vcpkg, into OUTPUT/installed/TRIPLET/{lib,include}, and their licences into share/, where vcpkg has them too.
# Set VCPKG_ROOT=OUTPUT for cargo afterwards. It needs no network. Run it unprivileged in the builder image of the target. Android needs ANDROID_NDK_HOME and ANDROID_API.
# On Windows it runs in the bash of Git for Windows, with make and nasm in PATH, and uses Visual Studio and LLVM.
set -euo pipefail
umask 022

triplet=$1 inputs=$2 jobs=${JOBS:-$(nproc)}
ports=$(cd "$(dirname "${BASH_SOURCE[0]}")/../res/vcpkg" && pwd)
output=$3/installed/$triplet
mkdir -p "$3/installed"
mkdir "$output" "$output/lib" "$output/include"
# Always the same name, because opus has the names of its files in the program. A random one made each Windows build different.
work=$3/work
mkdir "$work"
trap 'rm -rf "$work"' EXIT

sodium=() vpx_tools=() opus=()
case "$triplet" in
    x64-linux)
        export CC=${CC:-gcc-8} CXX=${CXX:-g++-8} AR=ar RANLIB=ranlib
        vpx=(--target=x86_64-linux-gcc --as=nasm)
        ;;
    arm64-android|x64-android)
        # Android's ABI promises NEON on every arm64 phone, and nothing newer. libvpx's code for newer instructions saves up to 8 %
        # more in the encoder and nothing in the decoder. It would have to be chosen at run time, and would crash where a kernel
        # reports instructions that only some of the cores have, as that of the Exynos 9810 does.
        arch=aarch64 abi=arm64-v8a vpx=(--target=arm64-android-gcc --disable-neon-dotprod --disable-runtime-cpu-detect)
        [ "$triplet" = arm64-android ] || { arch=x86_64 abi=x86_64 vpx=(--target=x86_64-android-gcc --as=nasm); }
        tools=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin
        export CC=$tools/$arch-linux-android$ANDROID_API-clang CXX=$tools/$arch-linux-android$ANDROID_API-clang++
        export AR=$tools/llvm-ar RANLIB=$tools/llvm-ranlib STRIP=$tools/llvm-strip
        sodium=(--host="$arch-linux-android") vpx_tools=(LD="$CXX")
        [ "$triplet" = x64-android ] || vpx_tools+=(AS="$CC")
        opus=(-DCMAKE_TOOLCHAIN_FILE="$ANDROID_NDK_HOME/build/cmake/android.toolchain.cmake" -DANDROID_ABI="$abi"
            -DANDROID_PLATFORM="android-$ANDROID_API")
        ;;
    x64-windows-static) ;;
    *) echo "unknown target: $triplet" >&2; exit 2 ;;
esac

unpack() { # PORT ARCHIVE STRIPPED_DIRECTORIES
    local port=$ports/$1 patch
    echo "$(grep -Eo '\b[0-9a-f]{128}\b' "$port/portfile.cmake")  $2" | sha512sum --check --strict -
    mkdir "$work/$1"
    tar -C "$work/$1" --strip-components="$3" -xzf "$2"
    for patch in $(sed -n '/^ *PATCHES/,/^)/p' "$port/portfile.cmake" | grep -Eo '[[:alnum:]_-]+\.patch'); do
        (cd "$work/$1" && GIT_CEILING_DIRECTORIES=$work git apply --ignore-whitespace --whitespace=nowarn "$port/$patch")
    done
    cd "$work/$1"
    mkdir -p "$output/share/$1"
    cat $(ls | grep -Ex 'LICENSE|COPYING|PATENTS') >"$output/share/$1/copyright"
}
logged() { # A build prints a lot, so show it only when it fails.
    "$@" >"$work/log" 2>&1 || { tail -n 60 "$work/log" >&2; echo "failed: $*" >&2; exit 1; }
}

if [ "$triplet" = x64-windows-static ]; then
    unset LINK # linker options such as /Brepro: bash would turn them into a path, and nothing is linked here
    vs=$(cygpath -u "$("/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe" -products '*' -latest -property installationPath)")
    # Rust cannot read the symbols of objects that Microsoft's linker is to optimize (/GL).
    build() { logged "$vs/MSBuild/Current/Bin/MSBuild.exe" "$1" -p:Configuration="$2" -p:Platform=x64 -p:PlatformToolset=v143 -p:WindowsTargetPlatformVersion=10.0 -p:WholeProgramOptimization=false -m -nologo; }

    unpack libsodium "$inputs/vcpkg-distfiles/libsodium-1.0.22.tar.gz" 1
    build builds/msvc/vs2022/libsodium/libsodium.vcxproj ReleaseLIB
    cp bin/x64/Release/v143/static/libsodium.lib "$output/lib/"

    unpack libvpx "$inputs/vcpkg-distfiles/libvpx-v1.17.0.tar.gz" 1
    mkdir out
    cd out
    # It only writes the project files here; Visual Studio compiles.
    logged ../configure --target=x86_64-win64-vs17 --enable-external-build --enable-static-msvcrt --as=nasm --enable-pic \
        --disable-examples --disable-tools --disable-docs --disable-unit-tests --disable-dependency-tracking
    logged make dist
    build vpx.vcxproj Release
    cp x64/Release/vpx.lib "$output/lib/"
    mkdir "$output/include/vpx"
    cp ../vpx/*.h "$output/include/vpx/"

    unpack libyuv "$inputs/libyuv-0faf8dd0e004520a61a603a4d2996d5ecc80dc3f.tar.gz" 0
    # Visual C++ leaves out most of the fast code, clang-cl does not.
    sources=$(sed -n '/^SET ( ly_source_files/,/^)/s/.*ly_src_dir}\/\([a-z0-9_]*\.cc\).*/source\/\1/p' CMakeLists.txt)
    logged xargs -P "$jobs" -n 1 clang-cl -nologo -O2 -DNDEBUG -MT -GS -EHsc -Iinclude -c <<<"$sources"
    logged llvm-lib -nologo -out:yuv.lib $(sed 's/^source\/\(.*\)\.cc$/\1.obj/' <<<"$sources")
    cp yuv.lib "$output/lib/"
    cp -r include/libyuv include/libyuv.h "$output/include/"

    unpack opus "$inputs/vcpkg-distfiles/opus-v1.5.2.tar.gz" 1
    logged "$vs/Common7/IDE/CommonExtensions/Microsoft/CMake/CMake/bin/cmake.exe" -S . -B out -G 'Visual Studio 17 2022' -A x64 \
        -DPACKAGE_VERSION=1.5.2 -DOPUS_X86_MAY_HAVE_AVX2=OFF -DOPUS_STATIC_RUNTIME=ON -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded
    build out/opus.vcxproj Release
    cp out/Release/opus.lib "$output/lib/"
    mkdir "$output/include/opus"
    cp include/*.h "$output/include/opus/"

    (cd "$output/lib" && sha256sum ./*.lib)
    exit
fi

unpack libsodium "$inputs/vcpkg-distfiles/libsodium-1.0.22.tar.gz" 1
logged ./configure "${sodium[@]}" --disable-shared --enable-static --disable-pie
logged make -j"$jobs"
cp src/libsodium/.libs/libsodium.a "$output/lib/"

unpack libvpx "$inputs/vcpkg-distfiles/libvpx-v1.17.0.tar.gz" 1
mkdir out
cd out
logged env "${vpx_tools[@]}" ../configure "${vpx[@]}" --enable-pic --enable-static --disable-shared --disable-examples --disable-tools \
    --disable-docs --disable-unit-tests --extra-cflags="-fstack-protector-strong -D_FORTIFY_SOURCE=2"
logged make -j"$jobs"
cp libvpx.a "$output/lib/"
mkdir "$output/include/vpx"
cp ../vpx/*.h "$output/include/vpx/"

unpack libyuv "$inputs/libyuv-0faf8dd0e004520a61a603a4d2996d5ecc80dc3f.tar.gz" 0
# The port's CMake file asks for a newer CMake than the Debian builder has. It only lists these files.
sources=$(sed -n '/^SET ( ly_source_files/,/^)/s/.*ly_src_dir}\/\([a-z0-9_]*\.cc\).*/source\/\1/p' CMakeLists.txt)
logged xargs -P "$jobs" -n 1 "$CXX" -O3 -DNDEBUG -fPIC -fstack-protector-strong -D_FORTIFY_SOURCE=2 -Iinclude -c <<<"$sources"
objects=$(sed 's/^source\/\(.*\)\.cc$/\1.o/' <<<"$sources")
"$AR" rcsD "$output/lib/libyuv.a" $objects
cp -r include/libyuv include/libyuv.h "$output/include/"

unpack opus "$inputs/vcpkg-distfiles/opus-v1.5.2.tar.gz" 1
# opus asks for CMake 3.16, the Debian builder has 3.10; it uses nothing newer. Its AVX2 code needs GCC 9, and the port leaves it out.
sed -i '1s/VERSION 3.16/VERSION 3.10/' CMakeLists.txt
mkdir out
cd out
logged cmake "${opus[@]}" -DCMAKE_BUILD_TYPE=Release -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DPACKAGE_VERSION=1.5.2 \
    -DOPUS_X86_MAY_HAVE_AVX2=OFF \
    -DCMAKE_C_FLAGS="-ffile-prefix-map=$work/opus=opus" ..
logged make -j"$jobs"
cp libopus.a "$output/lib/"
mkdir "$output/include/opus"
cp ../include/*.h "$output/include/opus/"

(cd "$output/lib" && sha256sum ./*.a)
