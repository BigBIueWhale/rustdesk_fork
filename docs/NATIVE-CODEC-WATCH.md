# Native Codec Advisory Watch

Native-Codec-Watch-Version: 1

This ledger covers the native C/C++ codec and media-adjacent libraries pulled by
`vcpkg.json`. Cargo/RustSec and Dart/OSV gates do not cover these vcpkg C/C++
libraries, so this watch is separate from `scripts/audit.sh` and
`scripts/dart-audit.sh`.

`scripts/native-codec-watch.sh` checks the package inventory, source pins and
recorded advisory blockers offline. Advisory freshness requires a separate review.
Appendix C #2b accepts the general in-process native-decoder residual and recommends
sandboxing; the previous worker sandbox was removed. That disposition does not
clear a specific advisory or establish decoder safety. Current evidence and missing
acceptance are recorded in [the hardening ledger](../HARDENING_STATUS.md#appendix-c-2b-native-decode-rce-surface--accepted-residual).

## Source Set

The root vcpkg manifest currently allows only these native packages:

- Package: cpu-features
- Package: libjpeg-turbo
- Package: libvpx
- Package: libyuv
- Package: oboe
- Package: opus

Forbidden native decoder expansion remains: no `ffmpeg`, no `mfx-dispatch`, no
`ffnvcodec`, and no `amd-amf` in `vcpkg.json`.

VCPKG_BASELINE: 120deac3062162151622ca4860575a33844ba10b

## Overlay-Pinned Libraries

Package: libvpx
Status: source remediated 2026-07-13; current .6 cold artifact validation has not run
Disposition: R-B13 / Appendix C #129 source-pinned, security-backported overlay; monitor upstream libvpx
advisories and treat applicable encoder or decoder memory-safety advisories as
release-blocking until patched or isolated as appropriate.
libvpx version: 1.15.2
libvpx port-version: 1
LIBVPX_SOURCE_REF: v1.15.2
libvpx SHA512: 824fe8719e4115ec359ae0642f5e1cea051d458f09eb8c24d60858cf082f66e411215e23228173ab154044bafbdfbb2d93b589bb726f55b233939b91f928aae0
LIBVPX_FIX_COMMIT: d5f35ac8d93cba7f7a3f7ddb8f9dc8bd28f785e1
libvpx patch SHA512: 2980e0504e207047d55e6c98dcc55c2a3c06315b4ec04d59c42d786657e03ba0e1c73a0718ac6635990aac25fc642b204a1d56e13501ce2bd9625996ad0310d8
Watch sources: webmproject/libvpx release/security notes, NVD/CVE, OSV, distro
security trackers.
CVE-2026-1861, also assigned CVE-2026-2447 by Ubuntu, is a heap-buffer overflow
in the VP9 encoder's `write_superframe_index` path. It is not evidence of a
viewer decoder vulnerability. Upstream commit
`d5f35ac8d93cba7f7a3f7ddb8f9dc8bd28f785e1` fixes the full-buffer and off-by-one
checks and returns zero when no superframe index fits. Both v1.15.2 and v1.16.0
predate that fix. This fork conservatively retains v1.15.2 and applies the exact
upstream patch as port revision 1.

The v1.15.2 archive, upstream patch bytes, and the complete Windows vcpkg acquisition
closure are SHA512-verified captures. The libvpx port accepts only the captured
`file://` inputs. Linux x64 and Android arm64 staged native trees carry a key over
the baseline, source/ref hashes, and complete libvpx overlay; a key mismatch
forces replacement rather than an existence-only skip. Each offline Windows
build verifies the same key and inputs, clears binary caching, removes a stale
installed libvpx, and rebuilds port revision 1 before Rust compilation. The
golden image supplies the toolchain but is not trusted to supply the compiled
libvpx or its acquisition archives.

The broader Appendix C #2b in-process decoder residual remains separately
accepted and SHOULD-sandbox. Closing this encoder CVE makes no claim that VP8/VP9
decoder memory-safety risk has been removed.

CVE-2025-5283, a libvpx encoder double-free in WebRTC's `enc_init_multi`, remains
N/A because the WebRTC path is excised (R-SV4).

Package: libyuv
Status: OPEN ADVISORY
Disposition: source corrected by in-tree port patches on 2026-12-21. The entry stays open
until the release libraries are rebuilt from the patched port and re-pinned.
libyuv version: 1857
libyuv port-version: 1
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

**Which builds get the patches.**

- `build-debian.sh` and `build-android.sh` compare the `.rustdesk-vcpkg-native-output-key-v1` of
  their native tree with its pin. The cached trees predate the patches, so both release builds
  refuse to run until those trees are rebuilt. That is intended: shipping the old library is a
  release blocker.
- `android-rust-check.sh` checks the arm64 tree against the same pin, so the focused Android
  compile check refuses in every lane until the rebuild.
- `online-fetch.sh` stops on a stale tree instead of replacing it, so move the old tree aside
  before rebuilding it: `online/inputs/vcpkg/installed/` holds `x64-linux` and `arm64-android`, and
  `online/candidates/android-emulator/vcpkg/installed/` holds `x64-android`.
- `build-windows.ps1` rebuilds libyuv from the port on every build instead of linking the golden
  image's copy.
- Lanes that authenticate a native tree only by its `..._CLOSURE_V1` digest, such as the Flutter
  peer and Android emulator lanes, still link the old library.
- Every `linux-pkg-config` build links Debian's unpatched `libyuv-dev`
  (`scripts/Dockerfile.devcheck`). No result from one says anything about this port.

**Remaining.** Rebuild the three native trees in the pinned builders, then re-pin
`SHA256_ONLINE_CLOSURE_V1` and the two `..._CLOSURE_V1` native digests. Run the port test in the
verifier VM, and a Windows build. Nothing uses `libjpeg-turbo` now that MJPEG is gone; removing it
also changes the native set listed in `requirements.html`, so do that before the rebuild.

Package: opus
Status: reviewed
Disposition: source-pinned overlay; monitor upstream Opus advisories and treat
audio decoder-memory-safety advisories as release-blocking until patched or
isolated by the decoder sandbox.
opus version: 1.5.2
opus SHA512: 4ffefd9c035671024f9720c5129bfe395dea04f0d6b730041c2804e89b1db6e4d19633ad1ae58855afc355034233537361e707f26dc53adac916554830038fab
Watch sources: xiph/opus release/security notes, NVD/CVE, OSV, distro security
trackers.

## Baseline-Resolved Libraries

Package: libjpeg-turbo
Baseline version: 3.1.1
Status: reviewed
Disposition: vcpkg-baseline-resolved dependency; monitor libjpeg-turbo
advisories and treat image-decoder memory-safety advisories as release-blocking
until patched or isolated by the decoder sandbox.
Baseline source: VCPKG_BASELINE
Watch sources: libjpeg-turbo upstream release/security notes, NVD/CVE, OSV,
distro security trackers.

Package: oboe
Baseline version: 1.8.0
Status: reviewed
Disposition: Android-only vcpkg-baseline-resolved audio I/O dependency; monitor
upstream Oboe advisories and Android platform security notes before Android
artifact release.
Baseline source: VCPKG_BASELINE
Watch sources: google/oboe release/security notes, NVD/CVE, OSV, Android
security bulletins.

Package: cpu-features
Baseline version: 0.10.1
Status: reviewed
Disposition: Android-only vcpkg-baseline-resolved CPU feature detection helper;
monitor upstream android/cpu_features advisories before Android artifact release.
Baseline source: VCPKG_BASELINE
Watch sources: google/cpu_features release/security notes, NVD/CVE, OSV,
Android security bulletins.

## Release Rule

Before a release claim, refresh the watch sources above against the pinned source
set. A newly applicable native-codec advisory is a release blocker unless the
dependency pin is intentionally advanced and rebuilt, the vulnerable path is
proven unreachable in the artifact, or the decoder sandbox isolates the affected
parser strongly enough to record an explicit risk acceptance.
