//! How many pictures of a scrolling page get through. The encoder leaves out what the bitrate does not allow.
use scrap::{
    codec::{EncoderApi, EncoderCfg},
    vpxcodec::{VpxEncoder, VpxEncoderConfig, VpxVideoCodecId},
};

const W: usize = 1280;
const H: usize = 800;

/// A page of text: glyphs of 8x14 pixels in lines of 18.
fn page(lines: usize) -> Vec<u8> {
    let mut seed = 7u64;
    let mut random = move || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    let glyphs: Vec<Vec<u8>> = (0..40).map(|_| (0..8 * 14).map(|_| [235, 235, 30, 130][random() % 4]).collect()).collect();
    let mut page = vec![235u8; W * lines * 18];
    for line in 0..lines {
        for column in 1..40 + random() % 80 {
            if random() % 6 == 0 {
                continue;
            }
            let glyph = &glyphs[random() % glyphs.len()];
            for row in 0..14 {
                let at = (line * 18 + 2 + row) * W + column * 9;
                page[at..at + 8].copy_from_slice(&glyph[row * 8..][..8]);
            }
        }
    }
    page
}

#[test]
fn a_page_that_scrolls_smoothly_keeps_its_pictures() {
    const PICTURES: usize = 60;
    const STEP: usize = 5;
    let page = page(100);
    let config = VpxEncoderConfig {
        width: W as _,
        height: H as _,
        quality: 2.0,
        codec: VpxVideoCodecId::VP9,
        keyframe_interval: None,
    };
    let mut encoder = VpxEncoder::new(EncoderCfg::VPX(config), false).unwrap();
    let format = encoder.yuvfmt();
    let mut data = vec![128u8; format.v + format.stride[2] * format.h / 2];
    let mut through = 0;
    for picture in 0..PICTURES {
        for row in 0..H {
            let from = (row + picture * STEP) * W;
            data[row * format.stride[0]..][..W].copy_from_slice(&page[from..from + W]);
        }
        through += encoder.encode(picture as i64 * 33, &data, 64).unwrap().count();
    }
    // Without the tuning for screens it is a quarter of them.
    assert!(through >= PICTURES * 9 / 10, "{through} of {PICTURES}");
}
