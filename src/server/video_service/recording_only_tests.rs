use super::*;
use crate::server::connection::video_egress_channel;
use hbb_common::message_proto::supported_decoding::PreferCodec;

struct UnusedCapturer;

impl TraitCapturer for UnusedCapturer {
    fn frame<'a>(&'a mut self, _timeout: Duration) -> std::io::Result<scrap::Frame<'a>> {
        Err(WouldBlock.into())
    }
}

#[test]
fn recording_continues_while_no_viewer_can_decode() {
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    let _viewer = scrap::codec::PeerDecoding::new(Some(SupportedDecoding::default()));
    let capture = CapturerInfo {
        origin: (0, 0),
        width: 64,
        height: 48,
        ndisplay: 1,
        current: 0,
        privacy_mode_id: INVALID_PRIVACY_MODE_CONN_ID,
        _capturer_privacy_mode_id: INVALID_PRIVACY_MODE_CONN_ID,
        capturer: Box::new(UnusedCapturer),
        saves: None,
        _memory: CaptureMemory::hold("recording only".to_owned(), &[Need::of(1, 1, None)]).unwrap().0,
    };
    let setup = |record_incoming| {
        let name = String::new();
        setup_encoder(
            &capture,
            name,
            1.0,
            false,
            record_incoming,
            VideoSource::Monitor,
        )
    };
    assert!(
        setup(false).is_err(),
        "nobody watches and nothing is recorded"
    );
    let (mut encoder, _, codec, _) = setup(true).unwrap();
    assert_eq!(codec, CodecFormat::Unknown);
    assert_eq!(Encoder::negotiated_codec(), CodecFormat::Unknown);

    let dir = std::env::temp_dir().join(format!(
        "recording-only-{}",
        hbb_common::uuid::Uuid::new_v4()
    ));
    std::fs::create_dir(&dir).unwrap();
    let mut workers = RecordingWorkers::default();
    let mut recorder = Some(
        workers
            .start(RecorderContext {
                server: true,
                id: "recording-only".into(),
                dir: dir.to_str().unwrap().into(),
                display_idx: 1,
                camera: false,
            })
            .unwrap(),
    );
    let service = GenericService::new("recording-only-test".into(), false);
    let (sender, mut receiver) = video_egress_channel();
    service.on_subscribe(ConnInner::new(72, None, Some(sender)));
    let controller = VideoFrameController::new(VideoSource::Monitor, 1).unwrap();
    let (mut failures, mut first_frame) = (0, true);
    for index in 0..3 {
        let yuv = vec![40 + index as u8 * 40; encoder.yuvfmt().buffer_len];
        controller.reset();
        let outcome = handle_one_frame(
            1,
            &service,
            &controller,
            EncodeInput::YUV(&yuv),
            index * 2000,
            &mut encoder,
            &mut recorder,
            &mut failures,
            &mut first_frame,
            64,
            48,
            codec != CodecFormat::Unknown,
            &mut None,
        );
        assert_eq!(outcome.unwrap(), ControlFlow::Continue(true));
        assert!(
            controller.wait_for_progress(Duration::ZERO, Duration::ZERO),
            "capture must not wait for a viewer"
        );
    }
    assert!(
        receiver.try_recv().is_none(),
        "the viewer cannot decode the recorded codec"
    );
    assert!(recorder.is_some());
    drop(recorder);
    drop(workers);
    let recorded: u64 = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().metadata().unwrap().len())
        .sum();
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(recorded > 0);
}

/// The other displays keep what was agreed on, and this one does not start anew again and again because it has something else.
#[test]
fn a_display_without_enough_memory_begins_with_less() {
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    let decoding = SupportedDecoding {
        ability_vp8: 1,
        ability_vp9: 1,
        i444: Some(CodecAbility { vp9: true, ..Default::default() }).into(),
        prefer: PreferCodec::VP9.into(),
        prefer_chroma: Chroma::I444.into(),
        ..Default::default()
    };
    let _viewer = scrap::codec::PeerDecoding::new(Some(decoding));
    assert!(Encoder::vp9_uses_i444() && Encoder::all_decode(CodecFormat::VP8));
    for (saves, vp9, all_colours) in [(None, true, true), (Some(Saves::Colours), true, false), (Some(Saves::Vp9), false, false)] {
        let capture = CapturerInfo {
            origin: (0, 0),
            width: 64,
            height: 48,
            ndisplay: 1,
            current: 0,
            privacy_mode_id: INVALID_PRIVACY_MODE_CONN_ID,
            _capturer_privacy_mode_id: INVALID_PRIVACY_MODE_CONN_ID,
            capturer: Box::new(UnusedCapturer),
            saves,
            _memory: CaptureMemory::hold("with less".to_owned(), &[Need::of(1, 1, None)]).unwrap().0,
        };
        let (encoder, config, codec, use_i444) =
            setup_encoder(&capture, String::new(), 1.0, false, false, VideoSource::Monitor).unwrap();
        // This is what the capture looks at in each round.
        assert_eq!((codec, use_i444), (Encoder::negotiated_codec(), Encoder::use_i444(&config)), "{saves:?}");
        let EncoderCfg::VPX(config) = config;
        assert_eq!(config.codec == VpxVideoCodecId::VP9, vp9, "{saves:?}");
        assert_eq!(encoder.yuvfmt().pixfmt == Pixfmt::I444, all_colours, "{saves:?}");
        assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP9);
    }
}
