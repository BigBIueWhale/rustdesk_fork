#!/usr/bin/env bash
# Type-check the Rust code of macOS on Linux. `scripts/fast check macos` runs it in its sandbox, with the toolchain that
# has Apple's standard library at /mnt.
#
# `cargo check` links nothing, so it needs no Mac. Without Apple's headers there are three stand-ins:
# - cpal gets its silent host in place of CoreAudio, which has the same interface;
# - C and Objective-C files are not compiled (apple-cc-shim.sh);
# - the headers of libvpx, libyuv and opus are those of the Linux libraries.
# So it cannot see Objective-C, whether Rust declares its functions correctly, or how the program behaves.
set -euo pipefail

target=aarch64-apple-darwin
stand_ins=/cargo-target/macos-stand-ins
installed=$stand_ins/vcpkg/installed/arm64-osx
rm -rf "$stand_ins"
mkdir -p "$installed/lib" /tmp/cargo-macos
ln -s /inputs/native-headers "$installed/include"
touch "$installed"/lib/lib{vpx,yuv,opus}.a

cp -r --no-preserve=mode /online/cargo-vendor/cpal-0.15.3 "$stand_ins/cpal"
rm -r "$stand_ins/cpal/src/host/coreaudio"
cp "$stand_ins/cpal/src/host/null/mod.rs" "$stand_ins/cpal/src/host/coreaudio.rs"
python3 -I - "$stand_ins/cpal/Cargo.toml" <<'PY'
import re, sys
path = sys.argv[1]
sections = re.split(r"(?m)^(?=\[)", open(path).read())
text = "".join(part for part in sections if not re.match(r'\[target\."cfg\((any\()?target_os = \\"(macos|ios)\\"', part))
open(path, "w").write(re.sub(r"(?ms)^screencapturekit = \[.*?\]$", "screencapturekit = []", text))
PY
# This replaces an entry of Cargo.lock, so the check runs without --locked. The sandbox forgets the changed file.
cat /tmp/cargo-home/config.toml - >/tmp/cargo-macos/config.toml <<EOF

[patch."https://github.com/rustdesk-org/cpal"]
cpal = { path = "$stand_ins/cpal" }
EOF

export PATH=/mnt/bin:/usr/bin:/bin RUSTC=/mnt/bin/rustc CARGO_HOME=/tmp/cargo-macos CARGO_TARGET_DIR=/cargo-target/macos
export VCPKG_ROOT=$stand_ins/vcpkg PKG_CONFIG_ALLOW_CROSS=1 SDKROOT=/tmp
export BINDGEN_EXTRA_CLANG_ARGS=--target=x86_64-unknown-linux-gnu
shim=/source/scripts/apple-cc-shim.sh
export CC_aarch64_apple_darwin=$shim CXX_aarch64_apple_darwin=$shim CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER=$shim
exec cargo check --offline --color never --lib --target "$target" --features flutter,unix-file-copy-paste
