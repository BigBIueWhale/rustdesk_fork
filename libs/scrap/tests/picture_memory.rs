//! All decoders share one budget. This is a process of its own, because the test uses the budget up.

use scrap::codec::{EncoderApi, EncoderCfg};
use scrap::picture_memory::{need_of, room, taken, Held, PRETENDED};
use scrap::vpxcodec::{VpxDecoder, VpxDecoderConfig, VpxEncoder, VpxEncoderConfig, VpxVideoCodecId};
use scrap::{Error, GoogleImage, ImageFormat, ImageRgb};
use VpxVideoCodecId::{VP8, VP9};

const MIB: usize = 1024 * 1024;

fn decoder(codec: VpxVideoCodecId) -> VpxDecoder {
    VpxDecoder::new(VpxDecoderConfig { codec }).unwrap()
}

/// What our host sends for a screen that changes: a key frame and frames that refer to earlier ones.
fn stream(codec: VpxVideoCodecId, width: usize, height: usize, frames: usize) -> Vec<Vec<u8>> {
    let config = VpxEncoderConfig { width: width as _, height: height as _, quality: 1.0, codec, keyframe_interval: None };
    let mut encoder = VpxEncoder::new(EncoderCfg::VPX(config), false).unwrap();
    let mut picture = vec![128; width * height * 3 / 2];
    (0..frames)
        .flat_map(|frame| {
            picture[frame * width..][..width].iter_mut().zip(0..).for_each(|(pixel, x)| *pixel = (x * 7 + frame) as u8);
            let encoded = encoder.encode(frame as i64 * 33, &picture, 1).unwrap();
            encoded.map(|frame| frame.data.to_vec()).collect::<Vec<_>>()
        })
        .collect()
}

/// Decodes the packets and returns the size of the last picture.
fn decode(decoder: &mut VpxDecoder, packets: &[Vec<u8>], rgb: &mut ImageRgb) -> Result<(usize, usize), Error> {
    for packet in packets {
        let image = decoder.decode(packet)?.expect("a picture");
        image.to(rgb).map_err(|error| error.downcast::<Error>().unwrap())?;
    }
    Ok((rgb.w, rgb.h))
}

#[test]
fn decoders_stay_inside_of_one_budget_and_give_it_back() {
    // With so much free, the budget is two fifths of all, whatever the other programs do and however long this takes.
    *PRETENDED.lock().unwrap() = Some((4096 * MIB, 4096 * MIB));
    assert_eq!(room(), 4096 * MIB / 5 * 2);
    for codec in [VP8, VP9] {
        let (small, large) = (stream(codec, 640, 480, 3), stream(codec, 3840, 2160, 30));
        let mut first = decoder(codec);
        let mut rgb = ImageRgb::new(ImageFormat::ABGR, 1);
        assert_eq!(decode(&mut first, &large, &mut rgb).unwrap(), (3840, 2160));
        let used = taken();
        println!("{codec:?} 3840x2160 holds {} MiB, the picture itself included", used / MIB);
        assert!(used > 3840 * 2160 * 4 + 2 * 3840 * 2160 * 3 / 2 && used < 180 * MIB, "{}", used);

        // Another session takes nearly everything else. A second decoder of this size then finds no room.
        let mut other = Held::default();
        other.resize(room() - 30 * MIB).unwrap();
        let (mut second, mut second_rgb) = (decoder(codec), ImageRgb::new(ImageFormat::ABGR, 1));
        let error = decode(&mut second, &large, &mut second_rgb).unwrap_err();
        let Error::NoMemory { missing } = error else { panic!("{:?}: {}", codec, error) };
        assert!(missing > 0 && missing < used, "{}", missing);
        // It asks again when so much is free.
        drop((second, second_rgb));
        let need = need_of(missing);
        assert!(room() < need && need < used + 30 * MIB, "{} {}", room() / MIB, need / MIB);
        let (mut second, mut second_rgb) = (decoder(codec), ImageRgb::new(ImageFormat::ABGR, 1));
        // It fits after a smaller resolution was chosen, and the first one never noticed.
        assert_eq!(decode(&mut second, &small, &mut second_rgb).unwrap(), (640, 480));
        assert_eq!(decode(&mut first, &large, &mut rgb).unwrap(), (3840, 2160));
        drop(other);
        assert!(room() >= need);
        assert_eq!(decode(&mut second, &large, &mut second_rgb).unwrap(), (3840, 2160));

        // A smaller picture takes less, not what the largest one took.
        drop((second, second_rgb));
        assert_eq!(decode(&mut first, &small, &mut rgb).unwrap(), (640, 480));
        assert!(taken() < 10 * MIB, "{codec:?} still holds {} MiB", taken() / MIB);
        drop(first);
        rgb.clear();
        assert_eq!(taken(), 0);
    }
    assert!(Held::default().resize(usize::MAX).is_err());
    assert_eq!(taken(), 0);
}
