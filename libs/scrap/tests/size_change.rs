//! A remote screen changes its size in the middle of a session: a new resolution, a phone that is turned. The host then
//! starts a new encoder (src/server/video_service.rs), and the viewer keeps its decoder. The new encoder's first frame has
//! to be a key frame, because the decoder refuses to predict from pictures of another size
//! (res/vcpkg/libvpx/0011-vp9-no-scaled-references.patch).

use scrap::codec::{EncoderApi, EncoderCfg};
use scrap::vpxcodec::{VpxDecoder, VpxDecoderConfig, VpxEncoder, VpxEncoderConfig, VpxVideoCodecId};
use scrap::GoogleImage;
use VpxVideoCodecId::{VP8, VP9};

const SIZES: [(usize, usize); 8] = [
    (1080, 2400), // a phone,
    (2400, 1080), // turned
    (1080, 2400), // and turned back
    (540, 1200),  // at half size
    (1920, 1080),
    (1366, 768),
    (2560, 1440),
    (641, 479),
];

#[test]
fn a_running_decoder_follows_every_change_of_the_size() {
    for &(codec, i444) in &[(VP8, false), (VP9, false), (VP9, true)] {
        let mut decoder = VpxDecoder::new(VpxDecoderConfig { codec }).unwrap();
        for (run, &(width, height)) in SIZES.iter().enumerate() {
            let config = VpxEncoderConfig {
                width: width as _,
                height: height as _,
                quality: 1.0,
                codec,
                keyframe_interval: None,
            };
            let mut encoder = VpxEncoder::new(EncoderCfg::VPX(config), i444).unwrap();
            let format = encoder.yuvfmt();
            let chroma_rows = if i444 { height } else { (height + 1) / 2 };
            let mut picture = vec![128; format.v + format.stride[2] * chroma_rows];
            let mut frames = 0;
            for step in 0..4 {
                // Each picture has another brightness, so that a frame of the former size could not pass for it.
                let brightness = (40 + 20 * run + 4 * step) as u8;
                picture[..format.stride[0] * height].fill(brightness);
                let packets: Vec<_> = encoder
                    .encode(step as i64 * 33, &picture, 64)
                    .unwrap()
                    .map(|frame| (frame.key, frame.data.to_vec()))
                    .collect();
                for (key, data) in packets {
                    let case = format!("{codec:?} i444={i444} {width}x{height} step {step}");
                    assert_eq!(key, frames == 0, "{}", case);
                    let image = decoder.decode(&data).expect(&case).expect(&case);
                    assert_eq!((image.width(), image.height()), (width, height), "{}", case);
                    let (planes, strides) = (image.planes(), image.stride());
                    for (x, y) in [(0, 0), (width / 2, height / 2), (width - 1, height - 1)] {
                        let shown = unsafe { *planes[0].add(y * strides[0] as usize + x) };
                        assert!(shown.abs_diff(brightness) <= 3, "{}: {} instead of {}", case, shown, brightness);
                    }
                    frames += 1;
                }
            }
            assert!(frames >= 2, "{:?} {}x{}: only {} frames", codec, width, height, frames);
        }
    }
}
