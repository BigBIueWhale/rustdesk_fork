//! Text that scrolls, pages that are turned, letters that are typed, at the usual quality. The encoder leaves out what the bitrate
//! does not allow.

use hbb_common::message_proto::video_frame::Union;
use scrap::codec::{EncoderApi, EncoderCfg, BR_BALANCED};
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
}

impl Session {
    fn new(codec: VpxVideoCodecId) -> Self {
        let config = VpxEncoderConfig { width: W as _, height: H as _, quality: BR_BALANCED, codec, keyframe_interval: None };
        let encoder = VpxEncoder::new(EncoderCfg::VPX(config), false).unwrap();
        let format = encoder.yuvfmt();
        let data = vec![128u8; format.v + format.stride[2] * format.h / 2];
        Self { encoder, decoder: VpxDecoder::new(VpxDecoderConfig { codec }).unwrap(), data, pictures: 0 }
    }

    /// The size of the frame and how much its picture is like the page from this line of pixels on, in dB. None: left out.
    fn show(&mut self, page: &Page, from: usize) -> Option<(usize, f64)> {
        assert!(from + H <= page.lines * LINE);
        let stride = self.encoder.yuvfmt().stride[0];
        let rows = |row: usize| &page.pixels[(from + row) * W..][..W];
        for row in 0..H {
            self.data[row * stride..][..W].copy_from_slice(rows(row));
        }
        self.pictures += 1;
        let message = self.encoder.encode_to_message(EncodeInput::YUV(&self.data), self.pictures * 33).unwrap()?;
        let frame = match message.union.unwrap() {
            Union::Vp8s(frames) | Union::Vp9s(frames) => frames.frames[0].data.to_vec(),
            _ => unreachable!(),
        };
        let shown = self.decoder.decode(&frame).unwrap().unwrap();
        let mut errors = 0u64;
        for row in 0..H {
            let line = unsafe { std::slice::from_raw_parts(shown.planes()[0].add(row * shown.stride()[0] as usize), W) };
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
fn a_picture_that_rests_becomes_sharp_and_letters_follow_at_once() {
    let mut page = Page::new(400);
    for codec in [VP8, VP9] {
        let mut session = Session::new(codec);
        assert!(!session.encoder.sharpen(), "{:?} has shown nothing yet", codec);
        let usual = session.encoder.bitrate();
        for step in 0..60 {
            session.show(&page, step * 3 * LINE);
        }
        let from = 59 * 3 * LINE;
        let steps: Vec<_> = std::iter::from_fn(|| session.encoder.sharpen().then(|| session.show(&page, from).unwrap())).take(9).collect();
        assert!(steps.len() == 3 && steps[2].1 > 38.0, "{:?} {:?}", codec, steps);
        assert_eq!(session.encoder.bitrate(), usual);
        // Somebody types. No letter is left out, each costs little, and they are not a reason to begin again each time.
        let mut again = 0;
        for letter in 0..60 {
            for row in 0..8 {
                page.pixels[(from + 401 + row) * W + 200 + letter * 9..][..5].fill(30);
            }
            let (size, _) = session.show(&page, from).unwrap_or_else(|| panic!("{:?}: letter {} was left out", codec, letter));
            assert!(size < 8_000, "{:?}: {} bytes for letter {}", codec, size, letter);
            while session.encoder.sharpen() {
                let (size, _) = session.show(&page, from).unwrap();
                assert!(size < 10_000, "{:?}: {} bytes again after letter {}", codec, size, letter);
                again += 1;
            }
        }
        assert!(again <= 15, "{:?}: {} pictures again", codec, again);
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
    let mut session = Session::new(VP9);
    for (step, brightness) in steps.iter().copied().enumerate() {
        let page = Page { lines: 100, pixels: vec![brightness; W * 100 * LINE] };
        if let Some((_, likeness)) = session.show(&page, 0) {
            // That is an error of 3.
            assert!(likeness > 38.5, "step {} to {}: {} dB", step, brightness, likeness);
        }
    }
}
