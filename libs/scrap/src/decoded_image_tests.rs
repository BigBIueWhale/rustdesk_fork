use crate::codec::{EncoderApi, EncoderCfg};
use crate::test_allocator::{arm, refusals, take_armed};
use crate::{GoogleImage, ImageFormat, ImageRgb, VpxDecoder, VpxDecoderConfig,
            VpxEncoder, VpxEncoderConfig, VpxVideoCodecId};
use hbb_common::message_proto::Chroma;

fn convert_native_images(warmed: bool) {
    let mut combinations = 0;
    for (codec, i444) in [(VpxVideoCodecId::VP8, false),
                           (VpxVideoCodecId::VP9, false),
                           (VpxVideoCodecId::VP9, true)] {
        let mut encoder = VpxEncoder::new(EncoderCfg::VPX(VpxEncoderConfig {
            width: 34,
            height: 32,
            quality: 1.0,
            codec,
            keyframe_interval: Some(1),
        }), i444).unwrap();
        let format = encoder.yuvfmt();
        let chroma_rows = if i444 { format.h } else { format.h / 2 };
        let yuv = vec![128; format.v + format.stride[2] * chroma_rows];
        let mut packets: Vec<Vec<u8>> = encoder.encode(0, &yuv, 64).unwrap()
            .map(|frame| frame.data.to_vec()).collect();
        packets.extend(encoder.flush().unwrap().map(|frame| frame.data.to_vec()));
        assert_eq!(packets.len(), 1);
        let mut decoder = VpxDecoder::new(VpxDecoderConfig { codec }).unwrap();
        let image = decoder.decode(&packets[0]).unwrap().unwrap();
        assert_eq!((image.width(), image.height()), (34, 32));
        for pixel_format in [ImageFormat::ARGB, ImageFormat::ABGR] {
            for alignment in [0, 64] {
                let mut reference = ImageRgb::new(pixel_format, alignment);
                image.to(&mut reference).unwrap();
                let stride = if alignment == 0 { 136 } else { 192 };
                assert_eq!(reference.raw.len(), stride * 32);
                for row in reference.raw.chunks_exact(stride) {
                    for pixel in row[..136].chunks_exact(4) {
                        assert_eq!(pixel, [130, 130, 130, 255]);
                    }
                }

                let mut destination = ImageRgb::new(pixel_format, alignment);
                destination.w = 3;
                destination.h = 1;
                destination.raw.extend_from_slice(b"old frame");
                if warmed {
                    image.to(&mut destination).unwrap();
                }
                let before = refusals();
                arm();
                let result = image.to(&mut destination);
                let unused_refusal = take_armed();
                if warmed {
                    assert!(unused_refusal);
                    result.unwrap();
                    assert_eq!(refusals(), before);
                } else {
                    assert!(!unused_refusal);
                    let error = result.unwrap_err();
                    assert!(matches!(error.downcast_ref(), Some(crate::Error::NoMemory { .. })), "{error}");
                    assert_eq!(refusals(), before + 1);
                    // The old picture was given up for the new one, and says so.
                    assert_eq!((destination.w, destination.h), (0, 0));
                    assert!(destination.raw.is_empty());
                    image.to(&mut destination).unwrap();
                }
                assert_eq!((destination.w, destination.h), (34, 32));
                assert_eq!(destination.raw, reference.raw);
                let mut invalid = ImageRgb::new(pixel_format, 3);
                invalid.w = 3;
                invalid.h = 1;
                invalid.raw.extend_from_slice(b"old frame");
                assert!(image.to(&mut invalid).is_err());
                assert_eq!((invalid.w, invalid.h), (3, 1));
                assert_eq!(invalid.raw, b"old frame");
                combinations += 1;
                println!("VIDEO_RGB_ALLOC_CASE=pass codec={codec:?} i444={i444} format={pixel_format:?} alignment={alignment} warmed={warmed} pixels=exact");
            }
        }
    }
    assert_eq!(combinations, 12);
    assert_eq!(refusals(), if warmed { 0 } else { 12 });
    println!("VIDEO_RGB_ALLOC_NATIVE=pass warmed={warmed} combinations=12 refusals={} pixels=exact", refusals());
}

#[test]
fn a_picture_without_memory_is_refused_and_the_next_one_converted() {
    convert_native_images(false);
}

#[test]
fn warmed_decoded_image_conversion_needs_no_allocation() {
    convert_native_images(true);
}

struct MissingChroma([u8; 64]);

impl GoogleImage for MissingChroma {
    fn width(&self) -> usize {
        8
    }

    fn height(&self) -> usize {
        8
    }

    fn stride(&self) -> [i32; 4] {
        [8, 4, 4, 0]
    }

    fn planes(&self) -> [*mut u8; 4] {
        let missing = std::ptr::null_mut();
        [self.0.as_ptr().cast_mut(), missing, missing, missing]
    }

    fn chroma(&self) -> Chroma {
        Chroma::I420
    }
}

#[test]
fn refused_color_conversion_is_reported() {
    let mut rgb = ImageRgb::new(ImageFormat::ARGB, 0);
    let error = MissingChroma([128; 64]).to(&mut rgb).unwrap_err();
    assert_eq!(error.to_string(), "native video color conversion failed: -1");
    assert_eq!((rgb.w, rgb.h), (0, 0));
}
