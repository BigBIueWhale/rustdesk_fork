//! Text that scrolls, pages that are turned, letters that are typed, at the usual quality. The encoder leaves out what the bitrate
//! does not allow.

use hbb_common::message_proto::video_frame::Union;
use scrap::codec::{EncoderApi, EncoderCfg, Part, BR_BALANCED, MAX_NATIVE_VIDEO_BATCH_BYTES};
use scrap::vpxcodec::{VpxDecoder, VpxDecoderConfig, VpxEncoder, VpxEncoderConfig, VpxVideoCodecId, VpxVideoCodecId::*};
use scrap::{EncodeInput, GoogleImage};

const W: usize = 1280;
const H: usize = 800;
/// Glyphs of 8x14 pixels stand in lines of so many.
const LINE: usize = 18;

struct Page {
    lines: usize,
    pixels: Vec<u8>,
}

impl Page {
    fn new(lines: usize) -> Self {
        let mut seed = 7u64;
        let mut random = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        let mut pixels = vec![235u8; W * lines * LINE];
        // Strokes, as letters have them, and no noise.
        let glyphs: Vec<[(usize, usize, bool); 3]> =
            (0..40).map(|_| [(); 3].map(|_| (random() % 6, random() % 6, random() % 2 == 0))).collect();
        for line in 0..lines {
            for column in 1..40 + random() % 80 {
                if random() % 6 == 0 {
                    continue;
                }
                for (x, y, is_upright) in glyphs[random() % glyphs.len()] {
                    for along in 0..8 {
                        let (x, y) = if is_upright { (x, y + along) } else { (x.min(1) + along * 3 / 4, y + 3) };
                        for wide in 0..2 {
                            pixels[(line * LINE + 2 + y) * W + column * 9 + x + wide * usize::from(is_upright)] = 30;
                        }
                    }
                }
            }
        }
        Self { lines, pixels }
    }
}

struct Session {
    encoder: VpxEncoder,
    decoder: VpxDecoder,
    data: Vec<u8>,
    pictures: i64,
    /// Of any pixel of the last picture.
    largest_error: u8,
}

impl Session {
    fn new(codec: VpxVideoCodecId) -> Self {
        let config = VpxEncoderConfig { width: W as _, height: H as _, quality: BR_BALANCED, codec, keyframe_interval: None };
        let encoder = VpxEncoder::new(EncoderCfg::VPX(config), false).unwrap();
        let format = encoder.yuvfmt();
        let data = vec![128u8; format.v + format.stride[2] * format.h / 2];
        Self { encoder, decoder: VpxDecoder::new(VpxDecoderConfig { codec }).unwrap(), data, pictures: 0, largest_error: 0 }
    }

    /// The size of the frame and how much its picture is like the page from this line of pixels on, in dB. None: left out.
    fn show(&mut self, page: &Page, from: usize) -> Option<(usize, f64)> {
        self.send(page, from, None)
    }

    /// The same page once more, when it rests.
    fn rest(&mut self, page: &Page, from: usize, bytes: usize) -> Option<(usize, f64)> {
        self.send(page, from, Some(Part { quality: BR_BALANCED, bytes }))
    }

    /// Until nothing is left to do. Returns how much the last picture is like the page.
    fn rest_long(&mut self, page: &Page, from: usize, quality: f32) -> Option<f64> {
        let mut likeness = None;
        while self.encoder.is_unfinished(quality) {
            likeness = Some(self.send(page, from, Some(Part { quality, bytes: 50_000 })).unwrap().1);
        }
        likeness
    }

    fn send(&mut self, page: &Page, from: usize, part: Option<Part>) -> Option<(usize, f64)> {
        assert!(from + H <= page.lines * LINE);
        let stride = self.encoder.yuvfmt().stride[0];
        let rows = |row: usize| &page.pixels[(from + row) * W..][..W];
        for row in 0..H {
            self.data[row * stride..][..W].copy_from_slice(rows(row));
        }
        self.pictures += 1;
        let input = match part {
            Some(part) => EncodeInput::Resting(&self.data, part),
            None => EncodeInput::YUV(&self.data),
        };
        let message = self.encoder.encode_to_message(input, self.pictures * 33).unwrap()?;
        let frame = match message.union.unwrap() {
            Union::Vp8s(frames) | Union::Vp9s(frames) => frames.frames[0].data.to_vec(),
            _ => unreachable!(),
        };
        let shown = self.decoder.decode(&frame).unwrap().unwrap();
        let mut errors = 0u64;
        self.largest_error = 0;
        for row in 0..H {
            let line = unsafe { std::slice::from_raw_parts(shown.planes()[0].add(row * shown.stride()[0] as usize), W) };
            self.largest_error = line.iter().zip(rows(row)).map(|(a, b)| a.abs_diff(*b)).max().unwrap().max(self.largest_error);
            errors += line.iter().zip(rows(row)).map(|(a, b)| u64::from(a.abs_diff(*b)).pow(2)).sum::<u64>();
        }
        Some((frame.len(), 10.0 * (255.0 * 255.0 / (errors as f64 / (W * H) as f64 + 1e-9)).log10()))
    }
}

#[test]
fn text_moves_when_it_is_scrolled_with_a_wheel() {
    let page = Page::new(400);
    let mut session = Session::new(VP9);
    // Three lines for each step. At this bitrate 17 of 60 fit, because each one costs little more than its new lines. Without the
    // tuning for screens nearly each costs a whole page, and 6 fit.
    let shown: Vec<_> = (0..60).filter_map(|step| session.show(&page, step * 3 * LINE)).collect();
    assert!(shown.len() >= 12, "{} of 60: {:?}", shown.len(), shown);
    assert!(shown[1..5].iter().all(|(size, _)| *size < 40_000), "{:?}", shown);
}

#[test]
fn a_picture_that_rests_becomes_sharp_in_parts_and_letters_follow_at_once() {
    for codec in [VP8, VP9] {
        // The line carries so much in a tenth of a second at 1, 10 and 100 Mbit/s.
        for (bytes, most_parts) in [(12_500, 40), (125_000, 4), (1_250_000, 2)] {
            let mut page = Page::new(400);
            let mut session = Session::new(codec);
            let usual = session.encoder.bitrate();
            for step in 0..60 {
                session.show(&page, step * 3 * LINE);
            }
            let from = 59 * 3 * LINE;
            let mut parts = Vec::new();
            while session.encoder.is_unfinished(BR_BALANCED) {
                parts.push(session.rest(&page, from, bytes).unwrap());
            }
            let case = format!("{:?}, {} bytes: {:?}", codec, bytes, parts);
            assert!(parts.len() <= most_parts && parts.last().unwrap().1 > 38.0, "{}", case);
            // The first one is the last page of the scrolling as a whole, if that was left out.
            assert!(parts[1..].iter().all(|(size, _)| *size < bytes * 5 / 2), "{}", case);
            assert_eq!(session.encoder.bitrate(), usual);
            assert!(session.rest(&page, from, bytes).is_none(), "there is nothing left");
            // Somebody types and rests after each letter. No letter is left out, and nothing but its place is sent again.
            for letter in 0..60 {
                for row in 0..8 {
                    page.pixels[(from + 401 + row) * W + 200 + letter * 9..][..5].fill(30);
                }
                let (size, _) = session.show(&page, from).unwrap_or_else(|| panic!("letter {} was left out, {}", letter, case));
                assert!(size < 8_000, "{} bytes for letter {}, {}", size, letter, case);
                if session.encoder.is_unfinished(BR_BALANCED) {
                    let (size, _) = session.rest(&page, from, bytes).unwrap();
                    assert!(size < 2_000, "{} bytes again after letter {}, {}", size, letter, case);
                }
                assert!(!session.encoder.is_unfinished(BR_BALANCED), "after letter {}, {}", letter, case);
            }
        }
    }
}

/// On a slow line the rate control has lowered the quality, and it comes back only later. The text that somebody reads does not wait for
/// that.
#[test]
fn a_resting_picture_has_the_quality_that_was_chosen() {
    let page = Page::new(400);
    for codec in [VP8, VP9] {
        let mut session = Session::new(codec);
        session.encoder.set_quality(0.1).unwrap();
        for step in 0..30 {
            session.show(&page, step * 3 * LINE);
        }
        let from = 29 * 3 * LINE;
        let usual = session.rest_long(&page, from, BR_BALANCED).unwrap();
        assert!(usual > 38.0, "{:?}: {} dB", codec, usual);
        // The quality of a moving picture returns, or falls again: the page is as sharp as it has to be.
        for quality in [BR_BALANCED, 0.1] {
            session.encoder.set_quality(quality).unwrap();
            assert_eq!(session.rest_long(&page, from, BR_BALANCED), None);
        }
        // The viewer chooses a better one while the page rests.
        let best = session.rest_long(&page, from, 1.5).unwrap();
        assert!(best > usual + 2.0, "{:?}: {} instead of {} dB", codec, best, usual);
        assert_eq!(session.rest_long(&page, from, BR_BALANCED), None, "and nobody makes it worse");
    }
}

#[test]
fn a_turned_page_is_sharp_at_once() {
    let page = Page::new(400);
    let mut session = Session::new(VP9);
    for _ in 0..30 {
        session.show(&page, 0);
    }
    let (size, likeness) = (0..5).find_map(|_| session.show(&page, 2_000)).expect("a picture soon after the turn");
    assert!(likeness > 38.0, "{} dB with {} bytes", likeness, size);
}

#[test]
fn an_area_of_one_color_stays_even() {
    // The brightness of the whole screen changes, as when a window opens or a picture fades.
    let steps = [140, 144, 148, 152, 152, 235, 16, 232, 200, 150, 120, 60, 60];
    for coarse_key_frames in [false, true] {
        // The libvpx of a distribution has no patch 0015, and there it is only the speed that keeps the areas even, without key frames.
        if coarse_key_frames && cfg!(feature = "linux-pkg-config") {
            continue;
        }
        let mut session = Session::new(VP9);
        for (step, brightness) in steps.iter().copied().enumerate() {
            if coarse_key_frames {
                session.encoder.set_quality(0.1).unwrap();
                session.encoder.force_key_frame();
            }
            let page = Page { lines: 100, pixels: vec![brightness; W * 100 * LINE] };
            if session.show(&page, 0).is_some() {
                assert!(session.largest_error <= 3, "step {} to {}, key frame {}: {}", step, brightness, coarse_key_frames, session.largest_error);
            }
        }
    }
}

/// Pages of noise and nothing else, which cost far more than anything that a screen shows.
fn noise(width: usize, height: usize, seed: u32) -> Vec<u8> {
    let mut random = seed;
    (0..width * height)
        .map(|_| {
            random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (random >> 16) as u8
        })
        .collect()
}

#[test]
fn after_a_huge_picture_the_next_ones_do_not_wait_for_seconds() {
    for codec in [VP8, VP9] {
        let mut session = Session::new(codec);
        let mut page = Page { lines: 200, pixels: noise(W, 200 * LINE, 1) };
        session.show(&page, 0);
        session.show(&page, 800);
        // Something small moves all the time, so the screen never rests.
        let mut last = 0;
        for picture in 1..=120 {
            page.pixels[(800 + 400) * W + picture * 8..][..8].fill(0);
            if session.show(&page, 800).is_some() {
                last = picture;
            }
            assert!(picture - last <= 32, "{:?}: nothing since picture {}", codec, last);
        }
    }
}

/// A viewer ends the session with a host that sends more than this at once.
#[test]
fn no_picture_is_larger_than_a_viewer_takes() {
    const WIDTH: usize = 3840;
    const HEIGHT: usize = 2160;
    for (codec, i444) in [(VP8, false), (VP9, true)] {
        let config = VpxEncoderConfig { width: WIDTH as _, height: HEIGHT as _, quality: 2.0, codec, keyframe_interval: None };
        let mut encoder = VpxEncoder::new(EncoderCfg::VPX(config), i444).unwrap();
        let format = encoder.yuvfmt();
        let rows = if i444 { HEIGHT } else { HEIGHT / 2 };
        let picture = noise(format.v + format.stride[2] * rows, 1, 7);
        let (mut time, mut sent, mut largest) = (0, 0, 0);
        let mut send = |encoder: &mut VpxEncoder, input| {
            time += 33;
            if let Some(message) = encoder.encode_to_message(input, time).unwrap() {
                let (Union::Vp8s(frames) | Union::Vp9s(frames)) = message.union.unwrap() else { unreachable!() };
                largest = largest.max(frames.frames.iter().map(|frame| frame.data.len()).sum::<usize>());
                sent += 1;
            }
        };
        send(&mut encoder, EncodeInput::YUV(&picture));
        // A line without any limit, and the best quality that somebody can choose.
        for _ in 0..40 {
            if encoder.is_unfinished(40.0) {
                send(&mut encoder, EncodeInput::Resting(&picture, Part { quality: 40.0, bytes: usize::MAX }));
            }
        }
        assert!(!encoder.is_unfinished(40.0));
        assert!(sent >= 2 && largest <= MAX_NATIVE_VIDEO_BATCH_BYTES, "{:?}: {} pictures, the largest has {} bytes", codec, sent, largest);
        println!("{:?}: {} pictures, the largest has {} bytes", codec, sent, largest);
    }
}
