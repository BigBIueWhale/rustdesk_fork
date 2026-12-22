#!/usr/bin/env bash
# Type-check the Rust code of macOS or iOS on Linux: apple-check.sh macos|ios. `scripts/fast check macos ios` runs it in its
# sandbox, with the toolchain that has Apple's standard library at /mnt.
#
# `cargo check` links nothing, so it needs no Mac. Without Apple's headers there are three stand-ins:
# - cpal gets its silent host in place of CoreAudio, which has the same interface;
# - C and Objective-C files are not compiled (apple-cc-shim.sh);
# - the headers of libvpx, libyuv and opus are those of our libraries for Linux.
# So it cannot see Objective-C, whether Rust declares its functions correctly, or how the program behaves.
set -euo pipefail

case "$1" in
    macos) target=aarch64-apple-darwin triplet=arm64-osx features=flutter,unix-file-copy-paste ;;
    ios) target=aarch64-apple-ios triplet=arm64-ios features=flutter ;;
    *) exit 2 ;;
esac
stand_ins=/cargo-target/$1-stand-ins
installed=$stand_ins/vcpkg/installed/$triplet
rm -rf "$stand_ins"
mkdir -p "$installed/lib" /tmp/cargo-apple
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
cat /tmp/cargo-home/config.toml - >/tmp/cargo-apple/config.toml <<EOF

[patch."https://github.com/rustdesk-org/cpal"]
cpal = { path = "$stand_ins/cpal" }
EOF

export PATH=/mnt/bin:/usr/bin:/bin RUSTC=/mnt/bin/rustc CARGO_HOME=/tmp/cargo-apple CARGO_TARGET_DIR=/cargo-target/$1
export VCPKG_ROOT=$stand_ins/vcpkg PKG_CONFIG_ALLOW_CROSS=1 SDKROOT=/tmp
export BINDGEN_EXTRA_CLANG_ARGS=--target=x86_64-unknown-linux-gnu
shim=/source/scripts/apple-cc-shim.sh
name=${target//-/_}
export "CC_$name=$shim" "CXX_$name=$shim" "CARGO_TARGET_${name^^}_LINKER=$shim"
exec cargo check --offline --color never --lib --target "$target" --features "$features"
