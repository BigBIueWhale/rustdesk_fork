//! The decoders refuse a frame of more than 40 * 1024 * 1024 pixels before they allocate anything for it
//! (res/vcpkg/libvpx/0009-decoder-pixel-limit.patch), and VP9 refuses to predict from pictures of another size (0011).
//! This passes only with the pinned libvpx: Debian's, which the `linux-pkg-config` feature links, does neither.
#![cfg(target_os = "linux")]

use scrap::codec::{EncoderApi, EncoderCfg};
use scrap::vpxcodec::{VpxDecoder, VpxDecoderConfig, VpxEncoder, VpxEncoderConfig, VpxVideoCodecId};
use scrap::{libc, Error, GoogleImage};
use VpxVideoCodecId::{VP8, VP9};

const MIB: usize = 1024 * 1024;

fn decoder(codec: VpxVideoCodecId) -> VpxDecoder {
    VpxDecoder::new(VpxDecoderConfig { codec }).unwrap()
}

/// A complete key frame of a grey picture.
fn key_frame(codec: VpxVideoCodecId, width: usize, height: usize) -> Vec<u8> {
    let config = VpxEncoderConfig {
        width: width as _,
        height: height as _,
        quality: 1.0,
        codec,
        keyframe_interval: None,
    };
    let mut encoder = VpxEncoder::new(EncoderCfg::VPX(config), false).unwrap();
    let picture = vec![128; width * height * 3 / 2];
    let mut frames = encoder.encode(0, &picture, 1).unwrap();
    let frame = frames.next().expect("a first frame");
    assert!(frame.key);
    frame.data.to_vec()
}

/// The start of a VP8 key frame.
fn vp8_header(width: u16, height: u16) -> Vec<u8> {
    let mut packet = vec![0x10, 0x02, 0x00, 0x9d, 0x01, 0x2a];
    packet.extend(width.to_le_bytes().iter().chain(&height.to_le_bytes()));
    packet.resize(64, 0);
    packet
}

enum Kind {
    Key,
    IntraOnly,
    /// Refers to the last frames, but declares its own size.
    Inter,
}

/// The start of a VP9 frame, up to and including its size.
fn vp9_header(kind: Kind, width: u32, height: u32) -> Vec<u8> {
    const SYNC: (u32, u32) = (0x498342, 24);
    let mut fields = vec![(0b10, 2), (0, 3)]; // frame marker; profile 0, no existing frame
    // Next, one bit each: inter frame, shown, error resilient.
    match kind {
        // color space and range
        Kind::Key => fields.extend([(0b010, 3), SYNC, (0, 4)].iter()),
        // intra-only; context reset; refreshed buffers
        Kind::IntraOnly => fields.extend([(0b100, 3), (1, 1), (0, 2), SYNC, (0xff, 8)].iter()),
        // context reset; refreshed buffers; three references; no size taken from them
        Kind::Inter => fields.extend([(0b110, 3), (0, 2), (0, 8), (0, 12), (0, 3)].iter()),
    }
    fields.extend([(width - 1, 16), (height - 1, 16)].iter());
    let mut packet = vec![0; 64];
    let bits = fields.iter().flat_map(|&(value, count)| (0..count).rev().map(move |bit| value >> bit & 1));
    for (index, bit) in bits.enumerate() {
        packet[index / 8] |= (bit as u8) << (7 - index % 8);
    }
    packet
}

/// Two VP9 frames in one packet, as for spatial layers. A look at the start of the packet shows only the first.
fn vp9_superframe(first: &[u8], second: &[u8]) -> Vec<u8> {
    const MARKER: u8 = 0b110 << 5 | 3 << 3 | 1; // four bytes per size, two frames
    let mut packet = [first, second].concat();
    packet.push(MARKER);
    packet.extend((first.len() as u32).to_le_bytes().iter().chain(&(second.len() as u32).to_le_bytes()));
    packet.push(MARKER);
    packet
}

fn address_space(field: &str) -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|line| line.starts_with(field)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap() * 1024
}

/// Runs `decode` and returns how much it raised the peak of this process's address space. That counts every
/// large allocation, whether it is used, kept or not.
fn growth<T>(decode: impl FnOnce() -> T) -> (T, usize) {
    // The peak never falls. Fill the gap below it, or an allocation that fits there would not show.
    let filler = Vec::<u8>::with_capacity(address_space("VmPeak:") - address_space("VmSize:"));
    std::hint::black_box(&filler);
    let before = address_space("VmPeak:");
    let result = decode();
    (result, address_space("VmPeak:") - before)
}

fn libvpx_version() -> &'static str {
    extern "C" {
        fn vpx_codec_version_str() -> *const std::os::raw::c_char;
    }
    unsafe { std::ffi::CStr::from_ptr(vpx_codec_version_str()) }.to_str().unwrap()
}

/// The error of a packet that must fail before the decoder allocates anything for it.
fn refusal(decoder: &mut VpxDecoder, packet: &[u8], case: &str) -> Error {
    let (result, grown) = growth(|| {
        decoder.decode(packet).map(|image| image.map(|image| (image.width(), image.height())))
    });
    match result {
        Err(error) if grown < 32 * MIB => error,
        result => panic!(
            "{case}: libvpx {} returned {result:?}, and the peak rose by {} MiB",
            libvpx_version(),
            grown / MIB,
        ),
    }
}

fn assert_refused(decoder: &mut VpxDecoder, packet: &[u8], case: &str) {
    let error = refusal(decoder, packet, case);
    assert!(matches!(error, Error::FrameTooLarge), "{}: {}", case, error);
}

fn assert_decodes(decoder: &mut VpxDecoder, packet: &[u8], width: usize, height: usize) {
    let image = decoder.decode(packet).unwrap().expect("a picture");
    assert_eq!((image.width(), image.height()), (width, height));
}

/// Runs `decode` while this process can get at most 32 MiB more memory.
fn without_memory<T>(decode: impl FnOnce() -> T) -> T {
    let mut old = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_AS, &mut old) }, 0);
    let limit = libc::rlimit { rlim_cur: (address_space("VmSize:") + 32 * MIB) as _, ..old };
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_AS, &limit) }, 0);
    let result = decode();
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_AS, &old) }, 0);
    result
}

// One test, because `growth` and `without_memory` concern the whole process.
#[test]
#[cfg_attr(feature = "linux-pkg-config", ignore = "needs our libvpx: `scripts/build deb` runs it")]
fn a_frame_of_a_forbidden_size_is_refused_before_it_is_allocated() {
    // Otherwise malloc raises this limit after each large block and keeps such blocks, and `growth` would miss their reuse.
    assert_eq!(unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024) }, 1);

    for &(width, height) in &[(8192, 5121), (16383, 16383)] {
        let packet = vp8_header(width, height);
        assert_refused(&mut decoder(VP8), &packet, &format!("first VP8 frame {width}x{height}"));
        let small = key_frame(VP8, 1024, 1024);
        let mut running = decoder(VP8);
        assert_decodes(&mut running, &small, 1024, 1024);
        assert_refused(&mut running, &packet, &format!("later VP8 frame {width}x{height}"));
        // The picture comes back as soon as a key frame has an acceptable size.
        assert_decodes(&mut running, &small, 1024, 1024);
    }

    let small = key_frame(VP9, 1024, 1024);
    for &(width, height) in &[(8192, 5121), (16384, 16384), (65536, 65536)] {
        for (name, packet) in [
            ("key", vp9_header(Kind::Key, width, height)),
            ("intra-only", vp9_header(Kind::IntraOnly, width, height)),
        ] {
            assert_refused(&mut decoder(VP9), &packet, &format!("first VP9 {name} frame {width}x{height}"));
        }
        for (name, packet) in [
            ("key", vp9_header(Kind::Key, width, height)),
            ("intra-only", vp9_header(Kind::IntraOnly, width, height)),
            ("second", vp9_superframe(&small, &vp9_header(Kind::Key, width, height))),
        ] {
            let mut running = decoder(VP9);
            assert_decodes(&mut running, &small, 1024, 1024);
            assert_refused(&mut running, &packet, &format!("later VP9 {name} frame {width}x{height}"));
            assert_decodes(&mut running, &small, 1024, 1024);
        }
    }

    // An inter frame of another size than its references, small and large. The first one has their size, and only its
    // missing contents are wrong.
    let mut running = decoder(VP9);
    assert_decodes(&mut running, &small, 1024, 1024);
    for &(width, height, reason) in &[
        (1024, 1024, "VPX_CODEC_CORRUPT_FRAME"),
        (1024, 1023, "VPX_CODEC_UNSUP_BITSTREAM"),
        (1023, 1024, "VPX_CODEC_UNSUP_BITSTREAM"),
        (512, 512, "VPX_CODEC_UNSUP_BITSTREAM"),
        (2048, 2048, "VPX_CODEC_UNSUP_BITSTREAM"),
        (8192, 5120, "VPX_CODEC_UNSUP_BITSTREAM"),
        (16384, 16384, "VPX_CODEC_UNSUP_BITSTREAM"),
    ] {
        let (packet, case) = (vp9_header(Kind::Inter, width, height), format!("VP9 inter frame {width}x{height}"));
        let error = refusal(&mut running, &packet, &case).to_string();
        assert!(error.contains(reason), "{}: {}", case, error);
        assert_decodes(&mut running, &small, 1024, 1024);
    }

    // One 8K display, four 4K displays in a row, and exactly the limit. Each picture has at least 47 MiB, which
    // also proves that `growth` sees what a decoder allocates.
    for &codec in &[VP8, VP9] {
        for &(width, height) in &[(7680, 4320), (15360, 2160), (8192, 5120)] {
            let packet = key_frame(codec, width, height);
            let mut decoder = decoder(codec);
            let ((), grown) = growth(|| assert_decodes(&mut decoder, &packet, width, height));
            assert!(grown > 47 * MIB, "{:?} {}x{} grew by {} MiB", codec, width, height, grown / MIB);
        }
    }

    // A frame of an accepted size can still fail for lack of memory. That must be a defined error, too
    // (0010-vp8-decoder-status.patch), and the decoder must recover.
    for &codec in &[VP8, VP9] {
        let (small, large) = (key_frame(codec, 1024, 1024), key_frame(codec, 8192, 5120));
        let mut decoder = decoder(codec);
        assert_decodes(&mut decoder, &small, 1024, 1024);
        let error = without_memory(|| decoder.decode(&large).err()).expect("this picture was decoded without memory for it");
        assert!(matches!(error, Error::NoMemory { .. }), "{:?}: {}", codec, error);
        assert_decodes(&mut decoder, &small, 1024, 1024);
        assert_decodes(&mut decoder, &large, 8192, 5120);
    }
}
