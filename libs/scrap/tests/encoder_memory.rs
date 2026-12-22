//! What a 4K display costs a host in its encoder. This passes only with the pinned libvpx
//! (res/vcpkg/libvpx/0012-zeroed-pages-from-the-system.patch): others hold 290 MB for VP8 and 620 for VP9.
#![cfg(target_os = "linux")]

use scrap::codec::{EncoderApi, EncoderCfg};
use scrap::vpxcodec::{VpxEncoder, VpxEncoderConfig, VpxVideoCodecId};

const WIDTH: usize = 3840;
const HEIGHT: usize = 2160;

/// Memory of this process that no file backs, in MB.
fn anonymous() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|line| line.starts_with("RssAnon:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap() / 1024
}

#[test]
fn an_encoder_takes_only_what_it_uses_and_gives_it_back() {
    let before = anonymous();
    for (codec, most) in [(VpxVideoCodecId::VP8, 160), (VpxVideoCodecId::VP9, 300)] {
        let config = VpxEncoderConfig {
            width: WIDTH as _,
            height: HEIGHT as _,
            quality: 0.67,
            codec,
            keyframe_interval: None,
        };
        let mut encoder = VpxEncoder::new(EncoderCfg::VPX(config), false).unwrap();
        let format = encoder.yuvfmt();
        let mut picture = vec![128u8; format.v + format.stride[2] * HEIGHT / 2];
        let mut encoded = 0;
        for frame in 0..12 {
            for (index, value) in picture[..format.stride[0] * HEIGHT].iter_mut().enumerate() {
                *value = ((index / 9 + frame * 5) % 220) as u8;
            }
            encoded += encoder.encode(frame as i64 * 33, &picture, 64).unwrap().count();
        }
        let used = anonymous() - before;
        println!("{codec:?} {WIDTH}x{HEIGHT}: {used} MB with the converted picture");
        assert!(encoded > 1 && used < most, "{codec:?}: {encoded} frames, {used} MB");
        drop((encoder, picture));
        scrap::picture_memory::give_back_to_the_system();
        let left = anonymous().saturating_sub(before);
        assert!(left < 40, "{codec:?} leaves {left} MB");
    }
}
