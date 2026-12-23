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
    is_key: bool,
    size: usize,
}

impl Session {
    fn new(codec: VpxVideoCodecId) -> Self {
        let config = VpxEncoderConfig { width: W as _, height: H as _, quality: BR_BALANCED, codec, keyframe_interval: None };
        let encoder = VpxEncoder::new(EncoderCfg::VPX(config), false).unwrap();
        let format = encoder.yuvfmt();
        let data = vec![128u8; format.v + format.stride[2] * format.h / 2];
        Self { encoder, decoder: VpxDecoder::new(VpxDecoderConfig { codec }).unwrap(), data, pictures: 0, largest_error: 0, is_key: false, size: 0 }
    }

    /// The size of the frame and how much its picture is like the page from this line of pixels on, in dB. None: left out.
    fn show(&mut self, page: &Page, from: usize) -> Option<(usize, f64)> {
        self.send(page, from, None)
    }

    /// The same page once more, after nothing has changed for a while.
    fn rest(&mut self, page: &Page, from: usize, bytes: usize) -> Option<(usize, f64)> {
        self.pictures += 10;
        self.send(page, from, Some(Part { quality: BR_BALANCED, bytes, is_still: true }))
    }

    fn is_unfinished(&self, quality: f32) -> bool {
        self.encoder.is_unfinished(&Part { quality, bytes: 0, is_still: true }, (self.pictures + 10) * 33)
    }

    /// Until nothing is left to do. Returns how much the last picture is like the page.
    fn rest_long(&mut self, page: &Page, from: usize, quality: f32) -> Option<f64> {
        let mut likeness = None;
        while self.is_unfinished(quality) {
            self.pictures += 10;
            likeness = Some(self.send(page, from, Some(Part { quality, bytes: 50_000, is_still: true })).unwrap().1);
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
        self.is_key = false;
        let message = self.encoder.encode_to_message(input, self.pictures * 33).unwrap()?;
        let (Union::Vp8s(frames) | Union::Vp9s(frames)) = message.union.unwrap() else { unreachable!() };
        let frame = frames.frames[0].data.to_vec();
        self.is_key = frames.frames[0].key;
        self.size = frame.len();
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
            while session.is_unfinished(BR_BALANCED) {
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
                if session.is_unfinished(BR_BALANCED) {
                    let (size, _) = session.rest(&page, from, bytes).unwrap();
                    assert!(size < 2_000, "{} bytes again after letter {}, {}", size, letter, case);
                }
                assert!(!session.is_unfinished(BR_BALANCED), "after letter {}, {}", letter, case);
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
            time += 330;
            if let Some(message) = encoder.encode_to_message(input, time).unwrap() {
                let (Union::Vp8s(frames) | Union::Vp9s(frames)) = message.union.unwrap() else { unreachable!() };
                largest = largest.max(frames.frames.iter().map(|frame| frame.data.len()).sum::<usize>());
                sent += 1;
            }
        };
        send(&mut encoder, EncodeInput::YUV(&picture));
        // A line without any limit, and the best quality that somebody can choose.
        let part = || Part { quality: 40.0, bytes: usize::MAX, is_still: true };
        for _ in 0..40 {
            if encoder.is_unfinished(&part(), i64::MAX / 2) {
                send(&mut encoder, EncodeInput::Resting(&picture, part()));
            }
        }
        assert!(!encoder.is_unfinished(&part(), i64::MAX / 2));
        assert!(sent >= 2 && largest <= MAX_NATIVE_VIDEO_BATCH_BYTES, "{:?}: {} pictures, the largest has {} bytes", codec, sent, largest);
        println!("{:?}: {} pictures, the largest has {} bytes", codec, sent, largest);
    }
}

/// Every pixel of a picture with these colours, or those next to it in the file, compared with what the viewer has.
struct Colours {
    encoder: VpxEncoder,
    decoder: VpxDecoder,
    size: (usize, usize),
    i444: bool,
    time: i64,
}

impl Colours {
    fn new(codec: VpxVideoCodecId, size: (usize, usize), i444: bool) -> Self {
        let config = VpxEncoderConfig { width: size.0 as _, height: size.1 as _, quality: BR_BALANCED, codec, keyframe_interval: None };
        let encoder = VpxEncoder::new(EncoderCfg::VPX(config), i444).unwrap();
        Self { encoder, decoder: VpxDecoder::new(VpxDecoderConfig { codec }).unwrap(), size, i444, time: 0 }
    }

    /// The start of each plane, its stride, width and height.
    fn planes(&self) -> [(usize, usize, usize, usize); 3] {
        let (format, (w, h)) = (self.encoder.yuvfmt(), self.size);
        let (cw, ch) = if self.i444 { (w, h) } else { ((w + 1) / 2, (h + 1) / 2) };
        [(0, format.stride[0], w, h), (format.u, format.stride[1], cw, ch), (format.v, format.stride[2], cw, ch)]
    }

    /// Without an edge, so that a coarse quantizer leaves only small errors. The next `seed` is as different as it can be.
    fn picture(&self, seed: usize) -> Vec<u8> {
        let mut picture = vec![128; self.planes().iter().map(|(start, stride, _, rows)| start + stride * rows).max().unwrap()];
        for (plane, (start, stride, width, height)) in self.planes().iter().enumerate() {
            for y in 0..*height {
                for x in 0..*width {
                    let phase = ((x + 2 * y) / 3 + 130 * seed + 20 * plane) % 260;
                    picture[start + y * stride + x] = (60 + phase.min(260 - phase)) as u8;
                }
            }
        }
        picture
    }

    /// The mean and the largest error of all planes, if there was something to send.
    fn send(&mut self, picture: &[u8], part: Option<Part>) -> Option<(f64, u8)> {
        self.time += if part.is_some() { 330 } else { 33 };
        let input = part.map_or(EncodeInput::YUV(picture), |part| EncodeInput::Resting(picture, part));
        let (Union::Vp8s(frames) | Union::Vp9s(frames)) = self.encoder.encode_to_message(input, self.time).unwrap()?.union.unwrap() else {
            unreachable!()
        };
        let planes = self.planes();
        let shown = self.decoder.decode(&frames.frames[0].data).unwrap().unwrap();
        assert_eq!((shown.width(), shown.height()), self.size);
        let (mut sum, mut count, mut largest) = (0u64, 0, 0);
        for (plane, (start, stride, width, height)) in planes.iter().enumerate() {
            for y in 0..*height {
                let line = unsafe { std::slice::from_raw_parts(shown.planes()[plane].add(y * shown.stride()[plane] as usize), *width) };
                for (a, b) in line.iter().zip(&picture[start + y * stride..]) {
                    sum += u64::from(a.abs_diff(*b));
                    largest = a.abs_diff(*b).max(largest);
                }
                count += width;
            }
        }
        Some((sum as f64 / count as f64, largest))
    }

    fn rest(&mut self, picture: &[u8]) {
        let part = Part { quality: BR_BALANCED, bytes: 12_500, is_still: true };
        while self.encoder.is_unfinished(&part, self.time + 330) {
            self.send(picture, Some(part)).unwrap();
        }
    }
}

const COLOURS: [(VpxVideoCodecId, bool); 3] = [(VP8, false), (VP9, false), (VP9, true)];

/// After the last part of a page the rate control changes the quality, and then something moves. Everything of it has to arrive, and not
/// only what lies in that part.
#[test]
fn after_a_part_the_whole_picture_moves_again() {
    for (codec, i444) in COLOURS {
        for size in [(1280, 800), (641, 479), (33, 47)] {
            for with_quality in [false, true] {
                let mut session = Colours::new(codec, size, i444);
                let case = format!("{:?} i444={} {:?} quality={}", codec, i444, size, with_quality);
                let first = session.picture(0);
                session.encoder.set_quality(0.1).unwrap();
                session.send(&first, None).unwrap();
                assert!(session.encoder.is_unfinished(&Part { quality: BR_BALANCED, bytes: 0, is_still: true }, 1_000), "{}", case);
                session.rest(&first);
                if with_quality {
                    session.encoder.set_quality(BR_BALANCED).unwrap();
                }
                let second = session.picture(1);
                let (mean, largest) = (0..40).find_map(|_| session.send(&second, None)).expect(&case);
                assert!(mean < 4.0 && largest < 24, "{}: {} mean, {} largest", case, mean, largest);
                session.rest(&second);
                // Nothing has to be sent again, so this shows what the viewer has.
                let (mean, largest) = (0..40).find_map(|_| session.send(&second, None)).expect(&case);
                assert!(mean < 2.0 && largest < 12, "{}: {} mean, {} largest at rest", case, mean, largest);
            }
        }
    }
}

/// Each viewer that joins, and each connection that begins anew, asks for a key frame. It has the whole page anew, and coarse.
#[test]
fn after_a_key_frame_a_page_that_rests_becomes_sharp_again() {
    let page = Page::new(400);
    for codec in [VP8, VP9] {
        let mut session = Session::new(codec);
        session.show(&page, 0);
        let sharp = session.rest_long(&page, 0, BR_BALANCED).unwrap_or(99.0);
        session.encoder.set_quality(0.1).unwrap();
        assert!(session.encoder.force_key_frame());
        let coarse = session.show(&page, 0).unwrap().1;
        assert!(coarse < 36.0 && session.is_unfinished(BR_BALANCED), "{:?}: {} dB", codec, coarse);
        let again = session.rest_long(&page, 0, BR_BALANCED).unwrap();
        assert!(again > 38.0, "{:?}: {} dB, {} before", codec, again, sharp);
    }
}

/// A recording wants a key frame now and then. If a part became that, the whole page would go at once and as fine as the part.
#[test]
fn a_part_is_no_key_frame() {
    let page = Page::new(400);
    for codec in [VP8, VP9] {
        let mut session = Session::new(codec);
        let config = VpxEncoderConfig { width: W as _, height: H as _, quality: BR_BALANCED, codec, keyframe_interval: Some(40) };
        session.encoder = VpxEncoder::new(EncoderCfg::VPX(config), false).unwrap();
        let mut keys = 0;
        for picture in 0..200 {
            // Each fifth step the page is another one, and rests in between.
            let part = Part { quality: BR_BALANCED, bytes: 5_000, is_still: picture % 20 != 0 };
            let from = picture / 20 * 100;
            session.pictures += 10;
            let is_part = session.is_unfinished(BR_BALANCED) && picture % 20 != 0;
            let input_part = if is_part { Some(part) } else { None };
            session.send(&page, from, input_part);
            keys += usize::from(session.is_key);
            assert!(!(is_part && session.is_key && session.size > 60_000), "{:?}: {} bytes", codec, session.size);
        }
        assert!((4..=7).contains(&keys), "{:?}: {} key frames", codec, keys);
    }
}

/// A spinner beside a text, and a small film. The text becomes sharp, and they go on.
fn film(page: &mut Page, picture: usize) { noisy_film(page, picture, 38) }

/// The more noise, the more bytes. With 38 it needs most of the bitrate, and with 60 more than that.
fn noisy_film(page: &mut Page, picture: usize, noise: usize) {
    let (left, top, width, height) = (160, 160, 960, 540);
    for y in 0..height {
        let line = &mut page.pixels[(top + y) * W + left..][..width];
        for (x, pixel) in line.iter_mut().enumerate() {
            *pixel = match y {
                y if y < 60 => if picture >> (x / 60).min(15) & 1 == 1 { 235 } else { 16 },
                // Edges, and between them the soft noise of a real film.
                y => {
                    let (column, row) = ((x + picture * 8) / 24, (y + picture * 8) / 24);
                    [30, 60, 100, 135, 165][(column * 7 + row * 13) % 97 * 31 % 5] + ((x * 7 + y * 13 + picture * 29) * 2_654_435 >> 9) as u8 % noise as u8
                }
            };
        }
    }
}

/// A film plays beside a page that rests. In its first row are fields that change now and then, and rest between that. Before, the encoder
/// began with a full budget again after each part, and the film took more than twice as many bytes.
#[test]
fn a_film_does_not_go_with_the_parts() {
    let mut lines = Vec::new();
    for codec in [VP8, VP9] {
        let [without, with] = [false, true].map(|has_parts| {
            let mut page = Page::new(100);
            let mut session = Session::new(codec);
            session.show(&page, 0);
            let (mut bytes, mut parts, mut pictures) = (0, 0, 0);
            for picture in 1..=180 {
                film(&mut page, picture);
                let part = Part { quality: BR_BALANCED, bytes: 50_000, is_still: false };
                let is_due = has_parts && picture % 6 == 0 && session.encoder.is_unfinished(&part, (session.pictures + 1) * 33);
                if let Some((size, _)) = session.send(&page, 0, if is_due { Some(part) } else { None }) {
                    // The page itself has to become sharp once.
                    if picture > 60 {
                        (bytes, pictures) = (bytes + size, pictures + 1);
                        parts += usize::from(is_due);
                    }
                }
            }
            (bytes, parts, pictures)
        });
        lines.push((with.0 < without.0 * 5 / 4, format!("{codec:?}: {} KB in {} pictures without parts, {} KB in {} pictures with {} parts", without.0 / 1000, without.2, with.0 / 1000, with.2, with.1)));
    }
    let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
    println!("{}", text);
    assert!(lines.iter().all(|(good, _)| *good), "\n{}", text);
}

/// A film that needs most of the bitrate beside a page that rests, with few pictures a second for a while because the network was bad. Before,
/// each part taught libvpx that fine pictures cost little. It spent far too much on the next ones, and then only seven came a second.
#[test]
fn a_film_moves_again_after_a_bad_network() {
    let mut lines = Vec::new();
    for codec in [VP8, VP9] {
        let [without, with] = [false, true].map(|has_parts| {
            let mut page = Page::new(100);
            let mut session = Session::new(codec);
            session.show(&page, 0);
            let mut counts = Vec::new();
            for (seconds, every, quality) in [(3, 1, BR_BALANCED), (10, 5, 0.45), (2, 1, 0.5), (4, 1, BR_BALANCED)] {
                session.encoder.set_quality(quality).unwrap();
                let (mut shown, mut bytes, mut parts, mut last_part) = (0, 0, 0, 0);
                for _ in 0..seconds * 30 / every {
                    session.pictures += every as i64 - 1;
                    let picture = session.pictures as usize;
                    film(&mut page, picture);
                    let part = Part { quality: BR_BALANCED, bytes: 50_000, is_still: false };
                    let is_due = has_parts && session.pictures >= last_part + 6 * every as i64 && session.encoder.is_unfinished(&part, (session.pictures + 1) * 33);
                    if is_due { last_part = session.pictures; parts += 1; }
                    if let Some((size, _)) = session.send(&page, 0, if is_due { Some(part) } else { None }) {
                        // The film stands still in a part.
                        shown += usize::from(!is_due);
                        bytes += size;
                    }
                }
                counts.push((shown / seconds, bytes / seconds / 1000, parts));
            }
            counts
        });
        // The page becomes sharp in the first seconds, and that takes its bytes.
        let is_good = without.iter().zip(&with).enumerate().all(|(phase, (without, with))| {
            with.0 * 10 >= without.0 * 8 && (phase == 0 || with.1 <= without.1 * 2)
        });
        lines.push((is_good, format!("{:?}: (pictures and KB a second, parts) without parts {:?}, with parts {:?}", codec, without, with)));
    }
    let text = lines.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n");
    println!("{}", text);
    assert!(lines.iter().all(|(good, _)| *good), "\n{}", text);
}

/// A film that needs more than the bitrate. VP8 leaves out three of four pictures when its budget is low, until that has recovered. Before,
/// each part took it down again, and the film stayed at seven pictures a second after an upload.
#[test]
fn no_part_goes_beside_a_film_that_needs_more_than_the_bitrate() {
    for codec in [VP8, VP9] {
        // Without that much noise it takes some of them.
        for (noise, is_short) in [(20, false), (60, true)] {
            let mut page = Page::new(100);
            let mut session = Session::new(codec);
            session.show(&page, 0);
            // Until one is shown: beside a picture that was left out no part goes anyway.
            for picture in 1.. {
                noisy_film(&mut page, picture, noise);
                if session.show(&page, 0).is_some() && picture > 150 {
                    break;
                }
            }
            let is_due = |is_still| session.encoder.is_unfinished(&Part { quality: BR_BALANCED, bytes: 50_000, is_still }, (session.pictures + 1) * 33);
            assert_eq!(is_due(false), !is_short, "{:?}, noise {}", codec, noise);
            // When the film stops, the text beside it has its turn.
            assert!(is_due(true), "{:?}, noise {}", codec, noise);
        }
    }
}

#[test]
fn what_moves_all_the_time_does_not_keep_the_text_coarse() {
    for codec in [VP8, VP9] {
        for side in [16, 320] {
            let mut page = Page::new(100);
            let mut session = Session::new(codec);
            session.encoder.set_quality(0.1).unwrap();
            session.show(&page, 0);
            session.encoder.set_quality(BR_BALANCED).unwrap();
            let (mut parts, mut behind) = (0, 0);
            for picture in 1..=240 {
                for row in 0..side {
                    page.pixels[(300 + row) * W + 700..][..side].fill((40 + picture * 7 % 160) as u8);
                }
                let part = Part { quality: BR_BALANCED, bytes: 25_000, is_still: false };
                let is_due = picture % 6 == 0 && session.encoder.is_unfinished(&part, (session.pictures + 1) * 33);
                parts += usize::from(is_due);
                session.send(&page, 0, if is_due { Some(part) } else { None });
                // It comes with the next picture then.
                behind = if session.encoder.is_behind() { behind + 1 } else { 0 };
                assert!(behind <= 1, "{:?} {}: picture {}", codec, side, picture);
            }
            let likeness = (0..40).find_map(|_| session.show(&page, 0)).unwrap().1;
            assert!(parts >= 3 && likeness > 38.0, "{:?} {}: {} parts, {} dB", codec, side, parts, likeness);
        }
    }
}
