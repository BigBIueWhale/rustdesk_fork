use super::*;
use crate::server::connection::{video_egress_channel, VideoEgressItem};
use std::sync::atomic::{AtomicBool, Ordering};

/// Each third failure looked like a success, and the viewers were told nothing.
#[test]
fn an_encoder_that_always_fails_never_counts_as_working() {
    let config = VpxEncoderConfig { width: 64, height: 48, quality: 1.0, codec: VpxVideoCodecId::VP8, keyframe_interval: None };
    let mut encoder = Encoder::new(EncoderCfg::VPX(config), false).unwrap();
    let service = GenericService::new("encoder-failure-test".into(), false);
    let controller = VideoFrameController::new(VideoSource::Monitor, 10_010).unwrap();
    let whole = vec![90; encoder.yuvfmt().buffer_len];
    let (mut failures, mut first_frame) = (0, true);
    let mut fails_after = |picture: &[u8], ms| {
        let picture = EncodeInput::YUV(picture);
        handle_one_frame(10_010, &service, &controller, picture, ms, &mut encoder, &mut None, &mut failures, &mut first_frame,
            64, 48, true, &mut None).unwrap();
        failures > 0
    };
    for n in 0..10 {
        assert!(fails_after(&[], n * 40), "{n}");
    }
    assert!(!fails_after(&whole, 400));
}

#[test]
fn a_frame_from_before_the_stop_is_not_sent() {
    let mut encoder = Encoder::new(
        EncoderCfg::VPX(VpxEncoderConfig {
            width: 64,
            height: 48,
            quality: 1.0,
            codec: VpxVideoCodecId::VP8,
            keyframe_interval: None,
        }),
        false,
    )
    .unwrap();
    let service = GenericService::new("capture-stop-test".into(), false);
    let (sender, mut receiver) = video_egress_channel();
    service.on_subscribe(ConnInner::new(73, None, Some(sender)));

    let sharing = Arc::new(AtomicBool::new(true));
    let controller = VideoFrameController::new(VideoSource::Monitor, 10_009)
        .unwrap()
        .capturing_while({
            let sharing = Arc::clone(&sharing);
            move || sharing.load(Ordering::SeqCst)
        });
    let screen = vec![90; encoder.yuvfmt().buffer_len];
    let (mut failures, mut first_frame) = (0, true);
    let mut send = |ms| {
        controller.reset();
        handle_one_frame(
            10_009,
            &service,
            &controller,
            EncodeInput::YUV(&screen),
            ms,
            &mut encoder,
            &mut None,
            &mut failures,
            &mut first_frame,
            64,
            48,
            true,
            &mut None,
        )
        .unwrap()
    };

    assert_eq!(send(0), ControlFlow::Continue(true));
    assert!(matches!(
        receiver.try_recv(),
        Some(VideoEgressItem::Frame(_))
    ));

    // The capture loop repeats its last picture while nothing new arrives.
    sharing.store(false, Ordering::SeqCst);
    assert_eq!(send(100), ControlFlow::Break(()));
    assert!(receiver.try_recv().is_none());
    assert!(!controller.is_capturing());
}
