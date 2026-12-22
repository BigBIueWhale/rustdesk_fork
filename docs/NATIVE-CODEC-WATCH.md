# Native Codec Advisory Watch

This ledger covers the native C/C++ libraries in `vcpkg.json`: the codecs and libsodium.
Cargo/RustSec and Dart/OSV gates do not see them, so this watch is separate from
`scripts/audit.sh` and `scripts/dart-audit.sh`.

`scripts/native-codec-watch.sh` checks offline that the manifest, ports, pins, archive list and
this ledger agree, and that no advisory is recorded as open. Advisory freshness requires a separate review.
Appendix C #2b accepts the general in-process native-decoder residual and recommends
sandboxing; the previous worker sandbox was removed. That disposition does not
clear a specific advisory or establish decoder safety. Current evidence and missing
acceptance are recorded in [the hardening ledger](../HARDENING_STATUS.md#appendix-c-2b-native-decode-rce-surface--accepted-residual).

## Source Set

The root vcpkg manifest allows only libsodium, libvpx, libyuv and opus. All four are overlay ports
in `res/vcpkg`.

Forbidden native decoder expansion remains: no `ffmpeg`, no `mfx-dispatch`, no
`ffnvcodec`, and no `amd-amf` in `vcpkg.json`.

VCPKG_BASELINE: 120deac3062162151622ca4860575a33844ba10b

## Libraries

Package: libsodium
Status: reviewed 2026-12-22 and tested on x64 Linux; no release library has been built from it yet
Disposition: the session cipher, the credential hash and the random numbers use it, so treat an
advisory in a function listed below as release-blocking.
libsodium version: 1.0.22
libsodium port-version: 0
libsodium SHA512: 8f392de781f09578d9a32000a4198e8d199ab910743017af3b3c5cae8053f745bcc885a9417fcaffb03b832400d829aef3a93c065bbb77b92598d882b6dcf187
Watch sources: jedisct1/libsodium releases and `stable` branch, NVD/CVE, OSV, distro security trackers.

`libs/libsodium-sys` replaces the crates.io crate and links only this library. That crate built
libsodium 1.0.18 from its own copy, and on Windows linked a prebuilt binary that it contained.

**What the fork calls**, through sodiumoxide: `crypto_secretbox` (XSalsa20-Poly1305), Argon2id key
derivation, `crypto_sign_open` (Ed25519, for the signed custom client configuration), HMAC-SHA-256, SHA-256, base64,
`randombytes`, `sodium_memcmp` and `sodium_memzero`.
SHA-512, HKDF and ristretto255 come from Rust crates. The sources of those functions were compared
between 1.0.18 and 1.0.22: the results are the same, so the wire format and stored credentials do not
change. On arm64, 1.0.22 fills the Argon2id memory with a NEON implementation of the same function.

**Why not 1.0.23.** It appeared on 2026-12-21, one day before this review. It adds AVX-512 code to
Salsa20, which carries every session byte, and changes nothing that the fork needs. Review it again once
it has been in use for a while. CVE-2025-69277 is fixed since 1.0.21, in a function that the fork does
not call.

The Linux port runs libsodium's own test suite on the library it has just built. The Android and Windows
builders cannot run it. Android ports are built for the API level that the application links against
(`ANDROID_NDK_API`). At vcpkg's own level, libsodium would import `getrandom`, which that level lacks.

**Initialization.** `libs/libsodium-sys` runs `sodium_init()` once before the first call. Before 2026-12-22 nothing did, and
libsodium kept its defaults. The choice affects three of the functions above, and BLAKE2b, which Argon2id uses:

| Function | Default | Selected on x64 | Selected on arm64 |
| --- | --- | --- | --- |
| Argon2id | Portable C; NEON on arm64 | AVX-512F, AVX2 or SSSE3 | NEON, unchanged |
| BLAKE2b | Portable C | AVX2, SSE4.1 or SSSE3 | Portable C, unchanged |
| Poly1305 | Portable C | SSE2; portable C on Windows | Portable C, unchanged |
| Salsa20 | SSE2 assembly on Linux and Android x64; portable C elsewhere | AVX2, else SSE2 | Portable C, unchanged |

All of them were already in 1.0.18, except the NEON one. `libs/libsodium-sys/tests/vectors.rs` checks that defaults and
selected implementations give the same fixed results. A run covers only the CPU it runs on, so arm64, Windows and the AVX-512F
Argon2 remain open.

Package: libvpx
Status: OPEN ADVISORY
Disposition: source corrected on 2026-12-22. The entry stays open until the release libraries are rebuilt.
A hostile host controls the decoder's input, so treat applicable decoder and encoder memory-safety
advisories as release-blocking until patched or isolated.
libvpx version: 1.17.0
libvpx port-version: 1
libvpx SHA512: be98d1b913575e538fefefe657c9944df85118fe2d0558361495a72c75ac6a2251048cb645fca49e60d6941c823a923f31d4ebc4de9b778008c267c42805b339
Watch sources: webmproject/libvpx release/security notes, NVD/CVE, OSV, distro
security trackers.

The build recipe is vcpkg's own port of 1.17.0, without the patches for platforms that the fork does not
build. Release 1.17.0 contains the fix for CVE-2026-1861, also assigned CVE-2026-2447, and decoder fixes for
a negative reference index, VP8 partition 0 and inter frames after a size change. The port adds five later
upstream fixes, each named in its patch:

| Patch | Upstream commits | Why it matters here |
| --- | --- | --- |
| `0006-vp8-decoder-errors.patch` | `5e680f30`, `ed2a5b57`, `d2413e2c` | A damaged VP8 frame was shown with stale pixels; a failed decoder restart led to a heap overflow; chroma could stay unwritten |
| `0007-vp9-decoder-reference-counts.patch` | `9f57624e` | A VP9 decode error released a frame buffer that was still in use |
| `0008-vp9-encoder-reused-partition-mv.patch` | `61cd1343` | The encoder could read past its motion vector cost table at the speed that `vpxcodec.rs` sets (7) |

`0009-decoder-pixel-limit.patch` is the fork's own. A stream declares its frame size, and libvpx allocates its buffers from
that. Both decoders now refuse more than 41,943,040 pixels before the first allocation, with `VPX_CODEC_UNSUP_FEATURE`, which
no other decoder error uses. That is what `GoogleImage::to` converts at most. 7680x4320 and 15360x2160 displays fit.
`libs/scrap/tests/frame_size_limit.rs` checks it for key and intra-only frames, first and later, for inter frames, and for the
second frame of a packet.

The limit still allows much memory for one display. VP9 can hold nine buffers, for eight references and the current frame. Each has
61 to 66 MiB, or 122 to 132 MiB with 4:4:4 color, and 7.5 MiB of motion vectors. With 51 to 55 MiB for the rest of the decoder, that
is about 670 to 720 MiB, or 1.2 to 1.3 GiB with 4:4:4, and 160 MiB for the converted picture. A host may use 16 displays. The viewer
needs a budget for all of them together, which is open in HARDENING_STATUS.md. A VP9 decoder does not give its buffers back when
the frames get smaller, so the size of the present frame says nothing about the memory that it holds.

`0010-vp8-decoder-status.patch` is the fork's own, too. When VP8 could not allocate the buffers for a new frame size, `vp8_decode`
returned -1, which is no `vpx_codec_err_t`. Rust reads that type as an enum, so the value was undefined behavior, and a host could
cause it when memory was short. It now returns the error that was recorded. Upstream still has this at `98963ebe`. All other statuses
that the fork can receive from both decoders and both encoders are values of the enum. The control `VP9E_SET_ROI_MAP` can also return
-1; do not call it without the same correction.

Of upstream's later commits up to `98963ebe`, those that change the decoder were read in full and the others by title.
Most are optimizations, or concern postprocessing, reference controls, fragment input, SVC, high bit depth, odd external
image sizes or two-pass encoding, which the fork does not use. Three others were left out for a reason:

- `7e000a41a` clears stale block pointers after an encoder gets smaller. The fork never changes the size of a running encoder.
- `a6d2b2afa` corrects a stride in the encoder's 4x4 intra search. Source and reconstruction buffers have the same width and
  border here, so their strides are equal.
- `ac888d610` rejects VP8 frames above a limit for each side, which `--size-limit` sets. The fork limits the area instead.

**Encoder output changes.** The API that `libs/scrap` uses is the same, but encoded bytes and rate control are
not. After a moderate scene change, one-pass CBR now raises the quantizer halfway to its maximum instead of all
the way, when its buffer allows it. Such a frame looks better and is larger. Picture quality and latency
therefore need a native check on the rebuilt libraries. None has run.

The broader Appendix C #2b in-process decoder residual remains separately
accepted and SHOULD-sandbox. These fixes make no claim that VP8/VP9 decoder
memory-safety risk has been removed.

CVE-2025-5283, a libvpx encoder double-free in WebRTC's `enc_init_multi`, remains
N/A because the WebRTC path is excised (R-SV4).

Package: libyuv
Status: OPEN ADVISORY
Disposition: source corrected by in-tree port patches on 2026-12-21. The entry stays open
until the release libraries are rebuilt from the patched port and re-pinned.
libyuv version: 1857
libyuv port-version: 2
LIBYUV_COMMIT: 0faf8dd0e004520a61a603a4d2996d5ecc80dc3f
libyuv SHA512: be6b343ab6c62e8f2d1571fedf25f5facbf7cd7fe8e1cc4949dab7549ad15f962c91ea43bf567785e54382d7689514f6b66d61bd56b3f38ba54ef51c5fd0da9b
Watch sources: chromium libyuv changes/security notes, NVD/CVE, OSV, distro
security trackers.

The pinned source has faults that upstream later fixed: `ScalePlane`, `_16` and `_12`
raise SIGFPE for 32,768 or more source rows, and `ARGBAffineRow_C` overflows `int`
(upstream `ef08f21f`, `1e2e3a35`, `0b9e5c92`). The fork patches the pin instead of moving
it: 761 upstream commits separate 1857 from `a8bf30eb`, and they replace most of the
SIMD kernels that the fork calls. Most of the relevant fixes conflict with 1857, so the
patches are derived here and only informed by upstream.

**What the fork calls.** `LIBYUV_API` in `libs/scrap/build.rs` lists the fourteen functions
that bindgen exposes; calling any other function does not compile. In the source they call
only `I420ToARGBMatrix`, `I444ToARGBMatrix`, `ARGBShuffle`, `ARGBCopy`, `CopyPlane`, the static
helpers in `rotate_argb.cc`, CPU detection and row kernels. Row kernels call only other row
kernels. None of them is a scaler, `ARGBAffineRow`, MJPEG, compare or planar-rotate function.

- Decode: `GoogleImage::to` calls `I420To{ARGB,ABGR}` or `I444To{ARGB,ABGR}`. Its output is
  capped at 160 MiB, so a peer cannot approach the `int` limits below.
- Capture: `convert_to_yuv` calls the RGB functions after `YuvConversionLayout` checks every
  plane, stride and dimension.
- Windows capture: `dxgi/mod.rs` calls `ARGBRotate` for rotated displays, after checking the
  acquired texture's size and the mapped pitch. `dxgi/gdi.rs` calls `ARGBMirror` and a 180-degree
  `ARGBRotate` for every frame it captures.

`mediacodec.rs` and `hwcodec.rs` also call libyuv, but no build selects their features. They are
outside this analysis, and `hwcodec.rs` cannot compile against the narrowed binding.

**`0001-remove-uncalled-code.patch`** compiles only the fourteen source files behind those
functions and deletes the functions that needed the removed files. Guards were rejected:
the scalers return `void`, so refusing bad input would have been reported as success.

**`0002-bound-called-conversions.patch`** makes the called functions free of `int` overflow
for every argument, given valid buffers, strides other than `INT_MIN` and a 64-bit
`ptrdiff_t`. Let W and H be the arguments, and M = `INT_MAX` = 2^31 - 1.

| Expression (patched source) | Range | Why it fits |
| --- | --- | --- |
| `-height` | H >= -M | `height == INT_MIN` is refused first |
| `(height - 1) * (ptrdiff_t)stride`, and the `ARGBRotate90/180/270` origins | < 2^62 | 64-bit product of two `int` values |
| `(ptrdiff_t)stride * 2` in the two-row loops | <= 2^32 | 64-bit product |
| `y += 2` while `y < height - 1` | y <= H <= M | the last admitted y is at most H - 2 |
| `width * 4`, `width * 2` | <= M - 3 | W <= M / 4 is checked first |
| `(int64_t)width * height` | < 2^60 | 64-bit product |
| coalesced `width *= height` | <= M / 4 (`CopyPlane`: M) | the 64-bit product is compared first |
| `n * BPP`, BPP <= 4, in the `row_any.cc` wrappers | <= M - 3 | n <= W, before or after coalescing |
| `(width * 4 + 31) & ~31` in `RGB565ToI420` | <= M | W <= (M - 31) / 4 is checked first |
| `(ptrdiff_t)row_size * 2`, `(ptrdiff_t)width * 4`, plus 63 for alignment | < 2^33 | 64-bit sums |
| `((halfwidth + 31) & ~31) * 2` in the NV12 functions | < 2^30 | halfwidth <= 2^28 |
| `(width >> 1) + (width & 1)`, `(height >> 1) + (height & 1)` | <= 2^30 | no addition to M |
| `((ptrdiff_t)n * src_stepx) * BPP` in `scale_any.cc` | <= 2^62 | n < 2^31, abs(step) <= 2^29, BPP = 4 |

A failed row allocation in `RGB565ToI420`, `ARGBToNV12`, `ABGRToNV12` or `ARGBRotate180`
returns 1 instead of writing through a null pointer. `align_buffer_64` maps a null
allocation to null and any other to at least 64, so the test is exact. Three SSSE3 chroma
kernels also gain the xmm3-xmm5 clobbers they lacked. Those registers are volatile in both
x64 calling conventions and nothing inlines the kernels, so the defect was latent.

The other reachable kernels were compared with every later upstream fix that names them.
AVX-512 selection already tests the BW and VL bits separately, and the `_Any` stack
buffers hold the widest call (32 pixels, 128 bytes per plane). One fix is left out:
`2fed9193` and `2fcc1272` replace `uint32_t` accesses in the C fallbacks of
`ScaleARGBRowDownEven` and `ARGBMirrorRow` that may be misaligned. x64 and arm64 allow them.

Every caller in a selected build now acts on the result. Previously `GoogleImage::to` and both
Windows callers discarded it and presented an unconverted frame as success.

**Support.** The proof, call map and kernel comparison above are reasoning over the source and
upstream history. The first accepted execution is
`scripts/smoke-verifier-vm-authority.sh --libyuv-port-tests` at commit `37bfa737`, which runs
`scripts/test-libyuv-port.py` in the no-NIC verifier VM with the pinned builder image and its
`g++-8 (Ubuntu 8.4.0-1ubuntu1~18.04) 8.4.0`:

`libyuv port: ok functions=14 identical_shapes=152064 overflows_before=55 overflows_after=0
null_writes_before=4 null_writes_after=0 arch=x64`

`identical_shapes` counts comparisons: 3,168 image shapes (132 widths, 8 heights, 3 paddings) for each
of 16 calls at 3 instruction levels. `overflows_before` counts the call and mode cases that overflow in
the unpatched source, not distinct defects.

Its output is `evidence/vm-storage/libyuv-port-tests-run.HPjp1vE1Uj.serial.log` on the SSD (SHA-256
`73a53c6bcf86fc2007b961c8b247f26eb862a7e2446489e216b16146833a5e16`). It covers the port as patched,
compiled by that compiler for x64, on a CPU with AVX2 and without AVX-512. It does not cover NEON, any
AVX-512 kernel, Windows, the application, or any library that ships: the native trees still have to
be rebuilt.

Its CMake file no longer looks for JPEG. With the MJPEG sources gone the lookup had no use, but it could still
have linked a JPEG library that happened to be installed.

Package: opus
Status: reviewed
Disposition: monitor upstream Opus advisories and treat
audio decoder-memory-safety advisories as release-blocking until patched or
isolated by the decoder sandbox.
opus version: 1.5.2
opus port-version: 0
opus SHA512: 4ffefd9c035671024f9720c5129bfe395dea04f0d6b730041c2804e89b1db6e4d19633ad1ae58855afc355034233537361e707f26dc53adac916554830038fab
Watch sources: xiph/opus release/security notes, NVD/CVE, OSV, distro security
trackers.

## How the Libraries Reach a Build

- `online-fetch.sh --vcpkg-distfiles` captures the release archives of libsodium, libvpx and opus, and the Windows
  build tools. libyuv is captured from its Git commit. The ports check each SHA-512 again.
- `online-fetch.sh` builds the `x64-linux`, `arm64-android` and `x64-android` trees in the acquisition VM. Each tree
  carries the key of its recipe: the ports, sources, producer script, builder image and, for Android, the NDK and API
  level. It stops on a tree with another key instead of replacing it, so move the old tree aside first:
  `online/inputs/vcpkg/installed/` holds the first two, `online/candidates/android-emulator/vcpkg/installed/` the third.
- `--maintenance-reproduce-vcpkg-x64`, `--maintenance-reproduce-vcpkg-arm64-android` and
  `--maintenance-reproduce-vcpkg-x64-android` build a tree again, compare it with the published one and print its digest
  for `pins.env`.
- `build-debian.sh`, `build-android.sh` and `android-rust-check.sh` refuse a tree with another key. The Flutter peer and
  Android emulator lanes check only the tree's digest, but every build needs `libsodium.a`, which older trees lack.
- `build-windows.ps1` deletes the libraries in the golden image and builds all four ports on every build. The golden image
  no longer builds any.
- `scripts/verify-native-libraries.py` reads the finished `librustdesk` in the `.deb`, the signed APK, the Windows bundle and
  the library that `dart-verify.sh` links. It fails unless that file loads none of the four libraries at run time, holds both
  messages of the decoder limit, and holds machine code of the other three as compiled in the tree of the build.
- `linux-pkg-config` builds use Debian's packages instead (`scripts/Dockerfile.devcheck`), and that image sets
  `SODIUM_USE_PKG_CONFIG` to say so for libsodium. No result from one says anything about these ports.

**Rebuild.** The trees in `online/` predate this set. The commands that build a tree stop when one with another key is there, so
the old ones go first. Their destination is another filesystem and the trees are read-only, so `mv` would copy a tree and then
fail to delete it.

Four conditions hold for the whole time:

- The main checkout must not change while a request runs, not even by a pull. `online-fetch-vm.sh` compares its commit, tree and
  status at the end and then fails. Landing on `origin/master` is harmless.
- Each request that builds or reproduces a tree needs 27 GiB of available RAM and runs alone
  ([Large runs](../scripts/README.md#large-runs)). Status 75 means that nothing was built or its result does not count: start it again.
- After a launcher was killed, every new run of every lane refuses until the steps in
  [Interrupted runs](../scripts/README.md#interrupted-runs) are done. After that, start the same request again: it removes what the
  interrupted one left in `online/`, and only checks a tree that is already complete.
- From step 2 on, Flutter peer builds, the Android emulator lane and `--windows-rust-check` fail in every lane, because they compare
  a tree with its pinned digest. They work again once step 5 has landed and the lane has merged it.

1. Make sure that nobody needs the old trees. The VM launcher of every worktree reads `online/` of the main checkout, whatever commit
   it tests.
   - Ask the lanes to start nothing new, and stop scripts that still have runs to start. The checks below cannot see those.
   - `bash scripts/smoke-verifier-vm-authority.sh --queue` must show no run and none that waits.
   - `pgrep -af -- '--norc -p -s -- .*/scripts'` must print no launcher. It runs under that command line, not under its file name.
     `pgrep -af online-fetch` must print nothing either. These find a launcher that has not joined the queue yet.
   - Delete the old trees (step 2) only under `flock -n` on `locks/heavy.lock` on the SSD, so that no run can start in between.
2. Copy these six out of `online/`, to `evidence/old-native-libraries/` on the SSD: the three trees named above, and
   `libvpx-v1.15.2.tar.gz`, `libvpx-d5f35ac8d93cba7f7a3f7ddb8f9dc8bd28f785e1.patch` and `libvpx-native-key.txt` from
   `online/inputs/vcpkg-distfiles/`, which nothing reads any more. Compare each tree with its copy with
   `online-input-provenance.py maintenance-print-root --tree`, and each file by SHA-256, and keep the digests there. Only then
   make the originals writable with `chmod -R u+w` and delete them.
3. In the main checkout, at the landed commit and with a clean tree, run `online-fetch.sh` once with each of these, in this order:
   `--vcpkg-distfiles`, `--flutter-peer-inputs` (x64-linux), `--maintenance-stage-vcpkg-arm64-android` and
   `--maintenance-stage-vcpkg-x64-android`. Two others look right but end with an error. `--android-build-inputs` stops at the Pub
   cache, before it builds the arm64 tree: `flutter/pubspec.lock` needs Flutter 3.47 and 32 packages that the cache lacks, and that
   step still uses Flutter 3.24.5. Without an argument the script does the same.
4. Run the three `--maintenance-reproduce-…` commands there. Each must pass; `pin=differs` is right at this point.
5. Pin the three digests they print: `SHA256_FLUTTER_PEER_VCPKG_X64_LINUX_CLOSURE_V1`, `SHA256_VCPKG_ARM64_ANDROID_CLOSURE_V1`
   and `SHA256_ANDROID_EMULATOR_VCPKG_X64_ANDROID_CLOSURE_V1`. Clear the two open entries above.

**Afterwards, when the Windows inputs are back.** `SHA256_ONLINE_CLOSURE_V1` covers all of `online/inputs`. On 2026-12-22 several
Windows inputs were missing there, among them `wix-nuget-packages` and `flutter-windows-engine.tar.gz`, and a digest without
them would pin an incomplete set. The golden Windows image `.harness-state/win11-golden.qcow2` was missing too. Acquire them, pin
that digest with `--maintenance-print-online-closure`, and run a Windows build. Until then everything that authenticates the whole of
`online/inputs` refuses to run, whatever the state of the native trees:

- builders: `build-debian.sh`, `build-android.sh`, `build-windows-vm.sh`, `provision-windows-vm.sh` and `build-release.sh`;
- gates: `verify.sh`, `dart-verify.sh`, `frb-codegen.sh`, `test-android-gradle-cache.sh`, and `android-rust-check.sh` except
  for its focused target check.

The Flutter peer build, the Android emulator lane and that focused check authenticate only the inputs they use. After step 5 the
peer build works. The two Android ones still fail until the change to one new Flutter version has landed, because
`flutter/pubspec.lock` does not resolve with the Flutter that they use. `dart-verify.sh` is the only gate that tests the release
libsodium and libvpx, so those tests wait as well.

## Release Rule

Before a release claim, refresh the watch sources above against the pinned source
set. A newly applicable native-codec advisory is a release blocker unless the
dependency pin is intentionally advanced and rebuilt, the vulnerable path is
proven unreachable in the artifact, or the decoder sandbox isolates the affected
parser strongly enough to record an explicit risk acceptance.
