use super::*;
use hbb_common::{
    bytes::Bytes,
    message_proto::{EncodedVideoFrame, EncodedVideoFrames},
};
use scrap::{
    codec::{EncoderApi, EncoderCfg},
    vpxcodec::{VpxEncoder, VpxEncoderConfig, VpxVideoCodecId},
};

fn first_frame() -> video_frame::Union {
    let config = VpxEncoderConfig {
        width: 64,
        height: 48,
        quality: 1.0,
        codec: VpxVideoCodecId::VP8,
        keyframe_interval: None,
    };
    let mut encoder = VpxEncoder::new(EncoderCfg::VPX(config), false).unwrap();
    let picture = vec![128; 64 * 48 * 3 / 2];
    let frames = encoder.encode(0, &picture, 1).unwrap().map(|frame| EncodedVideoFrame {
        data: Bytes::copy_from_slice(frame.data),
        key: frame.key,
        pts: frame.pts,
        ..Default::default()
    });
    let frames = EncodedVideoFrames { frames: frames.collect(), ..Default::default() };
    assert!(frames.frames[0].key);
    video_frame::Union::Vp8s(frames)
}

#[test]
fn a_recording_follows_the_viewer_to_another_monitor() {
    let dir = std::env::temp_dir().join(format!("viewer-recording-{}", hbb_common::uuid::Uuid::new_v4()));
    let context = RecorderContext {
        server: false,
        id: "peer".to_owned(),
        dir: dir.to_str().unwrap().to_owned(),
        display_idx: 0,
        camera: false,
    };
    let attempt = RecordingAttempt::new(context, Default::default());
    let mut writers = [0, 1].map(|display| attempt.writer(display).unwrap());
    let frame = first_frame();
    let mut show = |shown: &[usize], display: usize| {
        attempt.show(shown.iter().copied());
        assert!(writers[display].write(&frame, 64, 48));
        std::fs::read_dir(&dir).unwrap().count()
    };
    assert_eq!(show(&[1], 1), 1);
    assert_eq!(show(&[0], 1), 1, "a late frame of the monitor that the viewer has left");
    assert_eq!(show(&[0], 0), 1);
    assert_eq!(show(&[1], 1), 1);
    // Two monitors side by side are two videos.
    assert_eq!(show(&[0, 1], 0), 2);
    assert_eq!(show(&[0, 1], 1), 2);
    assert_eq!(show(&[0], 0), 2);

    drop(writers);
    let end = attempt.snapshot();
    assert_eq!((end.writers, attempt.files.lock().unwrap().open.len()), (0, 0));
    std::fs::remove_dir_all(&dir).unwrap();
}
