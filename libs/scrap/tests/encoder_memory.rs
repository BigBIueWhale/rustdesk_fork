//! What a 4K display costs a host in its encoder, first with a calm picture and then with noise. `src/server/capture_memory.rs`
//! counts on these numbers. This passes only with the pinned libvpx and our patches 0012 to 0014: others hold 290 MB for VP8 and
//! 620 for VP9, and 190 more with noise. So it runs in `scripts/build` only, and not with Debian's library in `scripts/fast`.
#![cfg(all(target_os = "linux", not(feature = "linux-pkg-config")))]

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
    for (codec, i444, calm, noisy) in [
        (VpxVideoCodecId::VP8, false, 120, 170),
        (VpxVideoCodecId::VP9, false, 250, 310),
        (VpxVideoCodecId::VP9, true, 400, 510),
    ] {
        // Each viewer that joins starts it anew, in the gaps that the former one has left. The last one has the best quality.
        for &quality in &[0.67, 0.67, 2.0] {
            let config = VpxEncoderConfig {
                width: WIDTH as _,
                height: HEIGHT as _,
                quality,
                codec,
                keyframe_interval: None,
            };
            let mut encoder = VpxEncoder::new(EncoderCfg::VPX(config), i444).unwrap();
            let format = encoder.yuvfmt();
            let chroma_height = if i444 { HEIGHT } else { HEIGHT / 2 };
            let mut picture = vec![128u8; format.v + format.stride[2] * chroma_height];
            let mut encoded = 0;
            let mut random = 1u32;
            for (noise, most) in [(false, calm), (true, noisy)] {
                for frame in 0..8 {
                    if noise {
                        for value in picture.iter_mut() {
                            random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                            *value = (random >> 16) as u8;
                        }
                    }
                    let time = if noise { 8 + frame } else { frame } as i64 * 33;
                    encoded += encoder.encode(time, &picture, 64).unwrap().count();
                }
                let used = anonymous().saturating_sub(before);
                println!("{codec:?} i444={i444} {WIDTH}x{HEIGHT} quality {quality}, noise={noise}: {used} MiB with the converted picture");
                assert!(encoded > 0 && used < most, "{:?} i444={} noise={}: {} frames, {} MiB", codec, i444, noise, encoded, used);
            }
            drop((encoder, picture));
            // As the server does when a capture ends.
            hbb_common::give_back::give_back_to_the_system();
        }
        let left = anonymous().saturating_sub(before);
        assert!(left < 40, "{:?} leaves {} MiB", codec, left);
    }
}
