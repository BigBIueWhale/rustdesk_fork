//! What a host encodes is what a viewer shows: whole pictures, compared with their source, through our own encoder and decoder.
//! libvpx has a patch of ours at the place where it packs a picture (res/vcpkg/libvpx/0013-small-tokens.patch). A mistake there
//! would give pictures that can be decoded and show something else.
//! Debian's libvpx damages its heap in one of these settings (docs/NATIVE-CODEC-WATCH.md), so this runs in `scripts/build` only.
#![cfg(all(target_os = "linux", not(feature = "linux-pkg-config")))]

use scrap::codec::{EncoderApi, EncoderCfg};
use scrap::vpxcodec::{VpxDecoder, VpxDecoderConfig, VpxEncoder, VpxEncoderConfig, VpxVideoCodecId};
use scrap::GoogleImage;
use VpxVideoCodecId::{VP8, VP9};

/// A user can choose up to 200 %. Then the encoder may leave nothing out.
const BEST: f32 = 2.0;
const USUAL: f32 = 0.67;

#[derive(Clone, Copy, Debug)]
enum Content {
    /// Black on white, with hard edges in the colours too.
    Text,
    /// The same, some lines further in each picture.
    Scrolling,
    /// The largest contrast that there is.
    Noise,
}

fn noise(seed: usize) -> u8 {
    let mixed = (seed as u32).wrapping_mul(2_654_435_761);
    let mixed = (mixed ^ mixed >> 15).wrapping_mul(2_246_822_519);
    if (mixed ^ mixed >> 13) & 1 == 0 { 0 } else { 255 }
}

fn sample(content: Content, plane: usize, x: usize, y: usize, step: usize) -> u8 {
    let y = match content {
        Content::Scrolling => y + 9 * step,
        _ => y,
    };
    if let Content::Noise = content {
        return noise(plane + 3 * (x + 8192 * (y + 8192 * step)));
    }
    // Letters of 8x12 whose strokes are two samples wide, on lines with gaps.
    let letter = noise(x / 8 + 977 * (y / 16)) as usize;
    let ink = y % 16 < 12 && (x % 8 < 2 || (y % 16) / 2 == 2 + letter % 3) && letter > 0;
    match (plane, ink) {
        (0, true) => 16,
        (0, false) => 235,
        // Coloured blocks as large as some letters.
        (_, _) if (x / 32 + y / 32 + plane) % 5 == 0 => 60,
        _ => 128,
    }
}

/// The number of threads of an encoder follows from the processors that this may use.
fn may_use(processors: usize) {
    unsafe {
        let mut all: hbb_common::libc::cpu_set_t = std::mem::zeroed();
        hbb_common::libc::CPU_ZERO(&mut all);
        (0..processors).for_each(|processor| hbb_common::libc::CPU_SET(processor, &mut all));
        // With fewer than that, all of them are used.
        hbb_common::libc::sched_setaffinity(0, std::mem::size_of_val(&all), &all);
    }
}

struct Case {
    codec: VpxVideoCodecId,
    i444: bool,
    width: usize,
    height: usize,
    processors: usize,
}

/// The largest mean difference of a sample, over all pictures and planes. The quality changes in the middle.
fn difference(case: &Case, content: Content, qualities: [f32; 2]) -> f64 {
    let &Case { codec, i444, width, height, processors } = case;
    may_use(processors);
    let name = format!("{codec:?} i444={i444} {width}x{height} processors={processors} {content:?} {qualities:?}");
    let config = VpxEncoderConfig { width: width as _, height: height as _, quality: qualities[0], codec, keyframe_interval: None };
    let mut encoder = VpxEncoder::new(EncoderCfg::VPX(config), i444).unwrap();
    let mut decoder = VpxDecoder::new(VpxDecoderConfig { codec }).unwrap();
    let format = encoder.yuvfmt();
    let (chroma_width, chroma_height) = if i444 { (width, height) } else { ((width + 1) / 2, (height + 1) / 2) };
    let planes = [(0, width, height), (format.u, chroma_width, chroma_height), (format.v, chroma_width, chroma_height)];
    let mut source = vec![0; format.v + format.stride[2] * chroma_height];
    let (mut worst, mut pictures) = (0.0f64, 0);
    for step in 0..6 {
        if step == 3 {
            encoder.set_quality(qualities[1]).unwrap();
        }
        for (plane, &(start, width, height)) in planes.iter().enumerate() {
            for y in 0..height {
                for x in 0..width {
                    source[start + y * format.stride[plane] + x] = sample(content, plane, x, y, step);
                }
            }
        }
        // Enough time between them that the encoder leaves none out.
        let packets: Vec<_> = encoder.encode(step as i64 * 2_000, &source, 64).unwrap().map(|frame| frame.data.to_vec()).collect();
        for packet in packets {
            let image = decoder.decode(&packet).expect(&name).expect(&name);
            assert_eq!((image.width(), image.height()), (width, height), "{}", name);
            pictures += 1;
            let (shown, strides) = (image.planes(), image.stride());
            for (plane, &(start, width, height)) in planes.iter().enumerate() {
                let mut sum = 0u64;
                for y in 0..height {
                    let shown = unsafe { std::slice::from_raw_parts(shown[plane].add(y * strides[plane] as usize), width) };
                    let source = &source[start + y * format.stride[plane]..][..width];
                    sum += shown.iter().zip(source).map(|(shown, source)| u64::from(shown.abs_diff(*source))).sum::<u64>();
                }
                worst = worst.max(sum as f64 / (width * height) as f64);
            }
        }
    }
    // After a picture that is much larger than it should be the encoder leaves out the next ones. That is so with noise, and in the
    // smallest sizes, for which it has hardly any bits.
    let least = if width < 64 || matches!(content, Content::Noise) { 1 } else { 4 };
    assert!(pictures >= least, "{}: only {} pictures", name, pictures);
    worst
}

#[test]
fn what_is_encoded_is_what_is_shown() {
    let mut cases = Vec::new();
    for (codec, i444) in [(VP8, false), (VP9, false), (VP9, true)] {
        let mut case = |width, height, processors| cases.push(Case { codec, i444, width, height, processors });
        for (width, height) in [(1, 1), (16, 16), (65, 65)] {
            case(width, height, 2);
        }
        for processors in [2, 4] {
            case(641, 479, processors);
        }
        // Up to four threads, and up to eight.
        case(1921, 1079, 8);
        case(2561, 1661, 16);
    }
    let mut lines = Vec::new();
    for case in &cases {
        let large = case.width > 1000;
        for (content, usual, best) in [(Content::Text, 9.0, 3.0), (Content::Scrolling, 14.0, 6.0), (Content::Noise, 110.0, 60.0)] {
            if large && matches!(content, Content::Scrolling) {
                continue;
            }
            for (qualities, most) in [([USUAL, BEST], usual), ([BEST, BEST], best)] {
                let difference = difference(case, content, qualities);
                lines.push((difference <= most, format!("{:?} i444={} {}x{} processors={} {content:?} {qualities:?}: {difference:.2} of at most {most}",
                    case.codec, case.i444, case.width, case.height, case.processors)));
            }
        }
    }
    for (good, line) in &lines {
        println!("{}{line}", if *good { "" } else { "TOO MUCH " });
    }
    assert!(lines.iter().all(|(good, _)| *good));
}
