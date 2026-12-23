# The native libraries

The program contains four libraries written in C that read data of others: libsodium (encryption), libvpx (video), libyuv (pictures) and opus
(sound). They are built from source, with our patches, from the recipes in `res/vcpkg`. `scripts/pins.env` names each version and its SHA-512.

`scripts/known-holes` does not see these libraries. **Before each release, and when you read about a hole, look at the
places below by hand.** A hole that a hostile computer can reach has to be corrected before a release.
`scripts/native-codec-watch.sh` only checks that recipes, pins and archives fit together.

ffmpeg, AV1 and the coding of video by a graphics card are not in the program.

| Library | Version | Where holes are announced |
| --- | --- | --- |
| libsodium | 1.0.22 | releases and branch `stable` of jedisct1/libsodium |
| libvpx | 1.17.0 | releases and commits of webmproject/libvpx |
| libyuv | commit `0faf8dd0` (version 1857) | commits of chromium/libyuv |
| opus | 1.5.2 | releases of xiph/opus |

For all of them also NVD, OSV and the security trackers of Debian and Ubuntu.

## How they get into the program

- `scripts/build-native-libraries.sh` compiles them for Linux and Android, without a network, each time a package is built. It takes about a
  minute. `build-windows.ps1` does the same on Windows.
- The build fails if the finished program does not contain the message of our frame limit, because then it does not contain our libvpx.
- Builds with the feature `linux-pkg-config`, such as the tests of `scripts/fast`, use the libraries of Debian instead. They say nothing about
  ours. `scripts/build deb` runs `frame_size_limit.rs`, `size_change.rs`, `picture_memory.rs`, `encoder_memory.rs` and `encoder_round_trip.rs`
  with our libvpx before it makes the package.

## libsodium

`libs/libsodium-sys` binds it, in place of the published crate, which brought 1.0.18 along and a ready-made library on Windows. It runs
`sodium_init()` before the first call; without that, libsodium uses its slowest code, and its random numbers are not protected against a second
thread that starts at the same time.

*What we use*, through sodiumoxide: `secretbox`, Argon2id, HMAC-SHA-256, SHA-256, Ed25519 signatures of the custom client configuration, base64,
random numbers, comparing and wiping. SHA-512, HKDF and ristretto255 come from Rust.

*Why not 1.0.23:* it adds AVX-512 code to the cipher that carries every byte, and nothing that we need. Look at it again when it has been in use
for a while.

`libs/libsodium-sys/tests/vectors.rs` compares fixed results. It has run on x86-64 with AVX2 and not on arm64, Windows or AVX-512.

## libvpx

A hostile computer chooses what the decoder reads. The patches on 1.17.0:

| Patch | From | Why |
| --- | --- | --- |
| `0006-vp8-decoder-errors` | upstream `5e680f30`, `ed2a5b57`, `d2413e2c` | A damaged VP8 frame was shown with old content, and a failed restart of the decoder wrote outside of its memory. |
| `0007-vp9-decoder-reference-counts` | upstream `9f57624e` | An error released a picture that was still in use. |
| `0008-vp9-encoder-reused-partition-mv` | upstream `61cd1343` | The encoder could read outside of a table at the speed that we use. |
| `0009-decoder-pixel-limit` | ours | More than 41,943,040 pixels in a frame are refused before memory is taken. 7680x4320 and 15360x2160 fit. `libs/scrap/tests/frame_size_limit.rs` tests it. |
| `0010-vp8-decoder-status` | ours | A failed allocation returned a value that is no error code, which is undefined in Rust. `VP9E_SET_ROI_MAP` can still do that; do not call it. |
| `0011-vp9-no-scaled-references` | ours | A picture that is predicted from pictures of another size is refused. Our encoder never makes one: each new size starts a new encoder, and that starts with a key frame (`libs/scrap/tests/size_change.rs`). Only a hostile computer could reach the code that scales. |
| `0012-zeroed-pages-from-the-system` | ours | Both encoders reserve room for every token that a picture could have, and cleared all of it by hand: 199 MB in VP8 and 400 MB in VP9 for a 4K display, for memory that is hardly ever used. `libs/scrap/tests/encoder_memory.rs` tests it. |
| `0013-small-tokens` | ours | A coefficient waits for the packer in 4 bytes instead of 16: a number for its table of probabilities instead of a pointer. With noise a 4K display took 190 MB more than a calm one, and a host had to keep that back for each. The bits of the result are the same as without it, compared in more than a thousand settings. Three assertions stop the build if a later libvpx has more tables than fit, and `libs/scrap/tests/encoder_round_trip.rs` compares whole pictures with their source. |
| `0014-zeroed-pages-again` | ours | Goes with 0012. In a gap that an earlier encoder has left, `calloc` clears by hand and so takes everything at once. On Linux and Android the pages are given back first. |
| `0015-vp9-flat-blocks` | ours | With the tuning for screens, an area of one color became uneven when the picture changed: 133 to 148 instead of 144. Such a block is now predicted by its mean value only, because the other predictions imply a transform that cannot represent a uniform difference. A build with the libvpx of a distribution uses speed 9 instead, which does the same (`Effort` in `libs/scrap/src/common/vpxcodec.rs`). |

`0003` to `0005` are for building only. Left out on purpose: upstream `7e000a41a` (we never change the size of a running encoder; a VP9 encoder that grows by 30 % while it runs
damages its heap in this version, with and without our patches, and `VpxEncoder::configure` refuses that), `a6d2b2afa` (our
two strides are equal) and `ac888d610` (a limit for each side; we limit the area).

*Memory.* A hostile computer can make one VP9 decoder take about 720 MiB, or 1.3 GiB with full color (4:4:4), and it can have sixteen displays.
So all pictures of the program share one budget, two fifths of the memory of the computer (`libs/scrap/src/common/picture_memory.rs`). It counts
what is held and not the size of the present pictures:

- VP9 gets every buffer from us (`vpx_codec_set_frame_buffer_functions`). A quarter is added for the motion vectors and modes that libvpx
  allocates by itself. Buffers of a former size are freed when libvpx has released them. After an error it reads no earlier picture until a
  key frame or an intra-only frame has emptied its list (`need_resync`), so a wrong count (`0007`) cannot lead it to a freed one.
- VP8 has no such function. Its key frame tells the size, and the decoder holds 8 bytes for each pixel before libvpx allocates.
- The converted picture, and four copies for each window with a texture or eight where Dart draws, count from the first picture on.

With our own encoder, a 3840x2160 display holds 78 MiB with VP9 and 94 with VP8, converted picture included, and its window 127 MiB, or 253 where
Dart draws. Not counted are the encoded frames that wait, at most 24 MiB for each display, and what libvpx allocates before it asks for the first
buffer, up to 40 MiB, which is freed at once if the display is refused. `libs/scrap/tests/picture_memory.rs` tests the budget.

*On phones* libvpx uses its NEON code, which every arm64 phone has, and in the emulator its x86 code. Compared with plain C, which was used before,
one processor core of a phone has to execute, in millions of instructions for each picture of a desktop that scrolls:

| 1 thread, arm64 | VP8 decode | VP9 decode | VP8 encode | VP9 encode |
| --- | --- | --- | --- | --- |
| 1920x1080, C → NEON | 132 → 21 | 103 → 26 | 308 → 85 | 450 → 131 |
| 2560x1440, C → NEON | 198 → 33 | 187 → 50 | 553 → 146 | 847 → 259 |

These are counts from qemu, not times. How long a phone needs has not been measured. On a PC, the same step from C to instructions of 128 bits
makes decoding 2.5 to 4.7 times faster and encoding 1.5 to 3 times. libvpx also has code for the newer instructions dotprod, i8mm and SVE. No
phone is promised to have them, they save nothing in the decoder and at most 8 % in the encoder, so they are not built in.

*Threads.* `codec_thread_num` in `libs/scrap/src/common/codec.rs` decides by the size of the picture and the number of cores, and not by what the
computer does while somebody connects, because the number stays for the whole session. One picture of a scrolling desktop, encoded with VP9 on
free cores of a fast PC, in milliseconds:

| Threads | 1 | 2 | 4 | 8 |
| --- | --- | --- | --- | --- |
| 1280x720 | 3.9 | **2.5** | 2.0 | 1.8 |
| 1920x1080 | 8.8 | 5.0 | **3.5** | 3.1 |
| 2560x1440 | 15.7 | 9.6 | **5.8** | 5.5 |
| 3840x2160 | 37 | 23 | 15 | **10** |

The bold ones are used, but at most half of the cores, and four on a phone. A thread takes 4 MiB in the encoder and nothing worth mentioning in the
decoder. Together the threads take hardly more processor time than one does (10 instead of 9 ms at 1920x1080), so other programs do not notice how many
there are. With all cores busy, a picture needs about 15 ms at 1920x1080, 25 at 2560x1440 and 50 at 3840x2160, with several threads as with one or
sooner.

VP8 gets one thread. Its threads wait for each other without sleeping (`vp8/common/threading.h`), and on a busy computer two of them needed 300 ms
for a picture that one encodes in 12. Its decoder can use several threads only for streams in several parts, and ours have one part.

*Damaged streams.* An hour of processor time went into 180,000 sessions with damaged packets, made from recordings of real sessions by a fuzzer
that follows the code coverage. AddressSanitizer and UndefinedBehaviorSanitizer found nothing, neither in the C code nor in that for PCs. All
7,454 sessions that reached new code also passed the memory and thread sanitizers, and the NEON code with AddressSanitizer in qemu. This is weak
evidence: the fuzzer found a check that had been removed on purpose after 93 sessions, but not the known faults of 1.15.2 in seven minutes. The
assembler code for PCs is not checked by a sanitizer. NEON and C show the same picture for every undamaged stream and every damaged one of VP9;
for 40 damaged ones of VP8 they differ, as SSE and C do for 23.

*The encoder of 1.17.0* makes other bytes than 1.15: after a change of the scene it raises the quantizer only halfway if its buffer allows it.
Such pictures look better and are larger. Whether that costs time has not been measured.

*A fault of older encoders.* libvpx 1.12.0, which Debian 12 has, writes outside of its memory when it packs a VP9 picture with all colours (4:4:4)
in two threads: found with noise in 641x479. Since 1.14.1 the memory for the second tile follows the colour format, and each write is checked. We
have 1.17.0. The 126 settings of `encoder_round_trip.rs` run there without a finding of AddressSanitizer, with the assembler code, which it does
not check, and with plain C. So a build with Debian's library must not be given to anybody.

## libyuv

The newest version differs from ours in 761 commits, which replace most of the code that we use, so the corrections are patches of our own.

`LIBYUV_API` in `libs/scrap/build.rs` lists the fourteen functions that the program can call. `0001-remove-uncalled-code.patch` removes everything
else, above all the scalers, which crash with very high pictures. `0002-bound-called-conversions.patch` makes the fourteen free of integer
overflow, and lets them report a failed allocation instead of writing to address 0. Our callers check the result, planes, strides and sizes.

On phones it uses NEON, which does the conversions with a ninth of the instructions.

`scripts/test-libyuv-port.py` compares the results with those of the original, for thousands of sizes. It has run on x86-64 without AVX-512 only.

The proof for the second patch, for anybody who changes it. W and H are the arguments and M = 2^31 − 1:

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

## opus

Without patches. On phones it uses NEON, which saves 6 to 7 % of its work. We give it one or two channels, fixed rates and packets of at most 4 KiB.
