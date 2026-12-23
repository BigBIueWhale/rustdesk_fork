use super::VideoHandler;
use hbb_common::{bytes::Bytes, message_proto::EncodedVideoFrame, message_proto::VideoFrame};
use scrap::{
    codec::{EncoderApi, EncoderCfg},
    vpxcodec::{VpxEncoder, VpxEncoderConfig, VpxVideoCodecId},
    CodecFormat,
};

const WIDTH: usize = 640;
const HEIGHT: usize = 480;

fn packet(data: Vec<u8>) -> VideoFrame {
    VpxEncoder::create_video_frame(
        VpxVideoCodecId::VP8,
        vec![EncodedVideoFrame {
            data: Bytes::from(data),
            key: true,
            ..Default::default()
        }],
    )
}

pub(super) fn visible_and_hidden_frames() -> (VideoFrame, VideoFrame) {
    visible_and_hidden_frames_at(WIDTH, HEIGHT, 128)
}

fn visible_and_hidden_frames_at(width: usize, height: usize, luma: u8) -> (VideoFrame, VideoFrame) {
    let mut encoder = VpxEncoder::new(
        EncoderCfg::VPX(VpxEncoderConfig {
            width: width as _,
            height: height as _,
            #[cfg(target_os = "android")]
            android_scale: 1,
            quality: 1.0,
            codec: VpxVideoCodecId::VP8,
            keyframe_interval: None,
        }),
        false,
    )
    .expect("native VP8 encoder");
    assert!(encoder.bitrate() > 0, "positive native encoder bitrate");
    let mut yuv = vec![128; width * height * 3 / 2];
    yuv[..width * height].fill(luma);
    let mut frames: Vec<_> = encoder
        .encode(0, &yuv, 1)
        .expect("encode")
        .map(|frame| (frame.key, frame.data.to_vec()))
        .collect();
    frames.extend(
        encoder
            .flush()
            .expect("flush")
            .map(|frame| (frame.key, frame.data.to_vec())),
    );
    assert_eq!(frames.len(), 1, "one native keyframe after flush");
    let (key, mut data) = frames.pop().expect("encoded keyframe");
    assert!(key);
    assert!(data.len() >= 10);
    assert_eq!(data[0] & 1, 0, "native VP8 keyframe tag");
    assert_ne!(data[0] & 0x10, 0, "native visible frame tag");
    let visible = packet(data.clone());
    // RFC 6386 section 9.1: show_frame=0 is a valid non-display frame.
    data[0] &= !0x10;
    (visible, packet(data))
}

fn decode(handler: &mut VideoHandler, frame: VideoFrame) -> hbb_common::ResultType<bool> {
    handler.handle_frame(&frame, &mut true, &mut None)
}

fn assert_visible(handler: &mut VideoHandler, frame: VideoFrame) {
    assert!(decode(handler, frame).expect("native visible decode"));
    assert_eq!((handler.rgb.w, handler.rgb.h), (WIDTH, HEIGHT));
    assert!(handler.rgb.raw.len() >= WIDTH * HEIGHT * 4);
    assert!(handler.decoder.valid());
}

#[test]
fn hidden_first_packet_preserves_healthy_decoder() {
    let (visible, hidden) = visible_and_hidden_frames();
    let mut handler = VideoHandler::new(CodecFormat::VP8, 0);
    assert!(!decode(&mut handler, hidden).expect("native hidden decode"));
    assert!(handler.decoder.valid());
    assert!(handler.rgb.raw.is_empty());
    assert_visible(&mut handler, visible);
}

#[test]
fn repeated_hidden_packets_preserve_visible_recovery() {
    let (visible, hidden) = visible_and_hidden_frames();
    let mut handler = VideoHandler::new(CodecFormat::VP8, 0);
    assert_visible(&mut handler, visible.clone());
    for _ in 0..5 {
        assert!(!decode(&mut handler, hidden.clone()).expect("native hidden decode"));
    }
    assert!(handler.decoder.valid());
    assert_visible(&mut handler, visible);
}

#[test]
fn hidden_packet_after_corruption_preserves_native_recovery() {
    let (visible, hidden) = visible_and_hidden_frames();
    let mut handler = VideoHandler::new(CodecFormat::VP8, 0);
    assert_visible(&mut handler, visible.clone());
    assert!(decode(&mut handler, packet(vec![0; 3])).is_err());
    assert!(!decode(&mut handler, hidden).expect("native hidden decode"));
    assert_visible(&mut handler, visible);
}

#[test]
fn visible_output_and_corrupt_packet_remain_distinct() {
    let (visible, _) = visible_and_hidden_frames();
    let mut handler = VideoHandler::new(CodecFormat::VP8, 0);
    assert_visible(&mut handler, visible);
    assert!(decode(&mut handler, packet(vec![0; 3])).is_err());
    assert!(handler.decoder.valid());
}

#[test]
fn visible_frame_survives_hidden_resolution_change_in_same_batch() {
    use hbb_common::message_proto::video_frame::Union;

    let (visible, _) = visible_and_hidden_frames_at(WIDTH, HEIGHT, 32);
    let (resized, hidden) = visible_and_hidden_frames_at(1280, 720, 224);
    let mut expected = VideoHandler::new(CodecFormat::VP8, 0);
    assert_visible(&mut expected, visible.clone());
    let expected_rgb = expected.rgb.raw;

    let mut batch = visible;
    let Some(Union::Vp8s(frames)) = &mut batch.union else {
        panic!("visible VP8 batch");
    };
    let Some(Union::Vp8s(hidden)) = hidden.union else {
        panic!("hidden VP8 batch");
    };
    frames.frames.extend(hidden.frames);
    let mut handler = VideoHandler::new(CodecFormat::VP8, 0);
    assert_visible(&mut handler, batch);
    assert!(handler.rgb.raw == expected_rgb, "last visible pixels survived hidden resize");

    assert!(decode(&mut handler, resized).expect("visible resized decode"));
    assert_eq!((handler.rgb.w, handler.rgb.h), (1280, 720));
    assert!(handler.rgb.raw.len() >= 1280 * 720 * 4);
    assert!(handler.decoder.valid());
}

#[test]
fn vp9_visible_batch_and_decoder_reset_preserve_native_output() {
    let mut encoder = VpxEncoder::new(
        EncoderCfg::VPX(VpxEncoderConfig {
            width: WIDTH as _,
            height: HEIGHT as _,
            #[cfg(target_os = "android")]
            android_scale: 1,
            quality: 1.0,
            codec: VpxVideoCodecId::VP9,
            keyframe_interval: None,
        }),
        false,
    )
    .expect("native VP9 encoder");
    let mut frames: Vec<_> = encoder
        .encode(0, &vec![128; WIDTH * HEIGHT * 3 / 2], 1)
        .expect("encode VP9")
        .map(|frame| EncodedVideoFrame {
            data: Bytes::copy_from_slice(frame.data),
            key: frame.key,
            ..Default::default()
        })
        .collect();
    frames.extend(
        encoder.flush().expect("flush VP9").map(|frame| EncodedVideoFrame {
            data: Bytes::copy_from_slice(frame.data),
            key: frame.key,
            ..Default::default()
        }),
    );
    assert_eq!(frames.len(), 1, "one native VP9 keyframe");
    assert!(frames[0].key);
    let single = VpxEncoder::create_video_frame(VpxVideoCodecId::VP9, frames.clone());
    let mut handler = VideoHandler::new(CodecFormat::VP9, 0);
    assert_visible(&mut handler, single);
    let expected = handler.rgb.raw.clone();
    frames.extend(frames.clone());
    let batch = VpxEncoder::create_video_frame(VpxVideoCodecId::VP9, frames);
    assert_visible(&mut handler, batch.clone());
    assert!(handler.rgb.raw == expected, "last visible VP9 batch pixels");
    handler.reset(None);
    assert_visible(&mut handler, batch);
    assert!(handler.rgb.raw == expected, "visible VP9 pixels after decoder reset");
}

#[cfg(target_os = "linux")]
mod worker_tests {
    use super::*;
    use crate::{
        client::{
            io_loop::viewer_video_refresh_channel, start_video_thread, video_mailbox,
            VideoControl, VideoControlAdmission, VideoFrameAdmission,
        },
        ui_session_interface::Session,
        viewer_pipeline_smoke_tests::ViewerPipelineUi,
    };
    use hbb_common::message_proto::{DisplayInfo, PeerInfo};
    use std::{
        panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc, Arc, RwLock,
        },
        thread,
        time::{Duration, Instant},
    };

    fn wait_until(mut complete: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !complete() {
            assert!(Instant::now() < deadline, "worker schedule deadline");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn decode_failure_schedule(replace: bool) -> (bool, bool) {
        let (mut visible, _) = visible_and_hidden_frames();
        visible.generation = 1;
        let session = Session::<ViewerPipelineUi>::default();
        session.lc.write().unwrap().peer_info = Some(PeerInfo {
            displays: vec![DisplayInfo {
                width: WIDTH as _,
                height: HEIGHT as _,
                ..Default::default()
            }],
            ..Default::default()
        });
        let (refresh_sender, _refresh_receiver) = viewer_video_refresh_channel();
        *session.video_refresh_sender.write().unwrap() = Some(refresh_sender);
        let (sender, receiver) = video_mailbox();
        let (published, publication) = mpsc::sync_channel(2);
        let (release, released) = mpsc::sync_channel(1);
        let mut first = true;
        let worker = start_video_thread(
            session.clone(),
            0,
            receiver,
            Arc::new(RwLock::new(None)),
            Arc::new(RwLock::new(None)),
            Default::default(),
            false,
            move |display, rgb, _, _| {
                assert_eq!(display, 0);
                published.send((rgb.w, rgb.h, rgb.raw.len())).expect("RGB callback");
                if first {
                    first = false;
                    released.recv_timeout(Duration::from_secs(5)).expect("release callback");
                }
                Ok(())
            },
        );

        let result = catch_unwind(AssertUnwindSafe(|| {
            assert_eq!(
                sender.admit_received_frame(visible.clone(), true, Instant::now()),
                VideoFrameAdmission::Queued
            );
            let (w, h, bytes) = publication.recv_timeout(Duration::from_secs(2)).expect("warm RGB");
            assert_eq!((w, h), (WIDTH, HEIGHT));
            assert!(bytes >= WIDTH * HEIGHT * 4);
            assert_eq!(sender.admit_control(VideoControl::Reset), VideoControlAdmission::RefreshRequired);
            let mut corrupt = packet(vec![0; 3]);
            corrupt.generation = 2;
            assert_eq!(
                sender.admit_received_frame(corrupt, true, Instant::now()),
                VideoFrameAdmission::Queued
            );

            // The callback gates dequeue. This write guard then gates the worker's
            // ordinary capability read after it dequeues the corrupt keyframe.
            let login = session.lc.write().unwrap();
            release.send(()).expect("release warm callback");
            wait_until(|| worker.is_finished() || sender.pending_frames() == Some(0));
            assert!(!worker.is_finished(), "worker exited before corrupt decode");
            assert_eq!(sender.pending_frames(), Some(0));
            assert!(!sender.shared.state.lock().unwrap().awaiting_keyframe,
                "corrupt keyframe expired before the gated decode");
            if replace {
                visible.generation = 3;
                assert_eq!(
                    sender.admit_received_frame(visible.clone(), true, Instant::now()),
                    VideoFrameAdmission::Queued
                );
            }
            drop(login);

            let receive_rgb = || {
                match publication.recv_timeout(Duration::from_secs(2)) {
                    Ok((w, h, bytes)) => {
                        assert_eq!((w, h), (WIDTH, HEIGHT));
                        assert!(bytes >= WIDTH * HEIGHT * 4);
                        true
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => false,
                    Err(error) => panic!("replacement RGB callback disconnected: {error}"),
                }
            };
            let refresh = |mut frame: VideoFrame, generation| {
                wait_until(|| sender.shared.state.lock().unwrap().awaiting_keyframe);
                assert!(sender.begin_refresh(), "native refresh admission");
                frame.generation = generation;
                assert_eq!(
                    sender.admit_received_frame(frame, true, Instant::now()),
                    VideoFrameAdmission::Queued
                );
            };
            if !replace {
                refresh(visible.clone(), 3);
            }
            let mut recovered = receive_rgb();
            if !replace && recovered {
                for cycle in 0..3 {
                    let mut corrupt = packet(vec![0; 3]);
                    corrupt.generation = 4 + cycle * 2;
                    assert_eq!(
                        sender.admit_received_frame(corrupt, true, Instant::now()),
                        VideoFrameAdmission::Queued
                    );
                    refresh(visible.clone(), 5 + cycle * 2);
                    recovered = receive_rgb();
                    if !recovered {
                        break;
                    }
                }
            }
            let unsupported = session.lc.read().unwrap().mark_unsupported.contains(&CodecFormat::VP8);
            (unsupported, recovered)
        }));

        let _ = release.try_send(());
        sender.close();
        worker.join().expect("exact native decoder worker joined");
        result.unwrap_or_else(|panic| resume_unwind(panic))
    }

    #[test]
    fn retired_decode_failure_keeps_replacement_codec_available() {
        let (unsupported, recovered) = decode_failure_schedule(true);
        assert!(!unsupported, "retired decode error disabled the replacement codec");
        assert!(recovered, "replacement keyframe did not reach the RGB callback");
    }

    #[test]
    fn current_decode_failure_recovers_same_codec_after_refresh() {
        let (unsupported, recovered) = decode_failure_schedule(false);
        assert!(!unsupported, "corrupt input permanently disabled the initialized codec");
        assert!(recovered, "current-error refresh did not restore RGB output");
    }

    #[test]
    fn a_picture_that_cannot_be_shown_is_explained_once_and_not_asked_for_again() {
        let session = Session::<ViewerPipelineUi>::default();
        session.lc.write().unwrap().peer_info =
            Some(PeerInfo { displays: vec![DisplayInfo::default()], ..Default::default() });
        let (refresh_sender, refreshes) = viewer_video_refresh_channel();
        *session.video_refresh_sender.write().unwrap() = Some(refresh_sender);
        let (sender, receiver) = video_mailbox();
        let (published, publication) = mpsc::channel();
        let (refuse, refused) = mpsc::channel();
        let picture = Arc::new(crate::client::PictureState::default());
        let worker = start_video_thread(
            session.clone(),
            0,
            receiver,
            Arc::new(RwLock::new(None)),
            Arc::new(RwLock::new(None)),
            picture.clone(),
            false,
            move |_, rgb, _, _| match refused.try_recv() {
                Ok(error) => Err(error),
                Err(_) => {
                    published.send((rgb.w, rgb.h)).unwrap();
                    Ok(())
                }
            },
        );
        let (visible, _) = visible_and_hidden_frames();
        let mut generation = 0;
        let received = std::cell::Cell::new(Instant::now());
        let mut send = |key| {
            generation += 1;
            let mut frame = visible.clone();
            frame.generation = generation;
            received.set(Instant::now());
            sender.admit_received_frame(frame, key, received.get())
        };
        let sentence = || picture.reason.lock().unwrap().clone().unwrap_or_default();
        let waits = || sender.shared.state.lock().unwrap().awaiting_keyframe;

        for (error, text, waits_for_memory) in [
            (scrap::Error::NoMemory { missing: 5 }, "not enough memory to show display {1}", true),
            (scrap::Error::FrameTooLarge, "resolution of display {1} is too high", false),
        ] {
            // The host starts its encoder anew for others, and the picture is as large as before.
            for _ in 0..3 {
                refuse.send(match error {
                    scrap::Error::NoMemory { missing } => scrap::Error::NoMemory { missing },
                    _ => scrap::Error::FrameTooLarge,
                }).unwrap();
                assert_eq!(send(true), VideoFrameAdmission::Queued);
                wait_until(|| sentence().contains(text) && waits());
                assert_eq!(picture.needs.load(Ordering::Relaxed) > 0, waits_for_memory);
                // The frames that refer to it are dropped in silence.
                assert_eq!(send(false), VideoFrameAdmission::AwaitingKeyframe);
            }
            // The loop writes it on the display, and nobody has to close anything.
            assert_eq!(session.ui_handler.message_boxes(), 0);
            session.ui_handler.picture_notes.lock().unwrap().insert(0, sentence());
            // Now it fits.
            assert_eq!(send(true), VideoFrameAdmission::Queued);
            assert_eq!(publication.recv_timeout(Duration::from_secs(2)), Ok((WIDTH, HEIGHT)));
            wait_until(|| sentence().is_empty());
            // What the host has said since it came is newer, however long it took to decode.
            wait_until(|| *picture.last_shown.lock().unwrap() == Some(received.get()));
            // It goes at once, and not when the loop looks the next time.
            wait_until(|| session.ui_handler.picture_notes.lock().unwrap().is_empty());
            assert_eq!(picture.needs.load(Ordering::Relaxed), 0);
        }
        assert_eq!(refreshes.try_recv(), None);
        sender.close();
        worker.join().unwrap();
    }
    /// A slow computer draws fewer pictures than it could decode. What nobody sees costs the time for drawing.
    #[test]
    fn the_decoder_waits_until_the_window_has_taken_the_last_picture() {
        let session = Session::<ViewerPipelineUi>::default();
        session.lc.write().unwrap().peer_info =
            Some(PeerInfo { displays: vec![DisplayInfo::default()], ..Default::default() });
        let (refresh_sender, _refreshes) = viewer_video_refresh_channel();
        *session.video_refresh_sender.write().unwrap() = Some(refresh_sender);
        let (sender, receiver) = video_mailbox();
        let (published, publication) = mpsc::channel();
        let picture_waits = session.ui_handler.picture_waits.clone();
        let waits = picture_waits.clone();
        let worker = start_video_thread(
            session,
            0,
            receiver,
            Arc::new(RwLock::new(None)),
            Arc::new(RwLock::new(None)),
            Default::default(),
            true,
            move |_, _, _, _| {
                waits.store(true, Ordering::Relaxed);
                published.send(()).unwrap();
                Ok(())
            },
        );
        let (visible, _) = visible_and_hidden_frames();
        let mut generation = 0;
        let mut send = || {
            generation += 1;
            let mut frame = visible.clone();
            frame.generation = generation;
            assert_eq!(sender.admit_received_frame(frame, true, Instant::now()), VideoFrameAdmission::Queued);
        };
        let shown_within = |millis| publication.recv_timeout(Duration::from_millis(millis)).is_ok();
        for _ in 0..3 {
            send();
            assert!(shown_within(2000));
            send();
            assert!(!shown_within(150) && sender.pending_frames() == Some(1), "the window has not taken the picture");
            picture_waits.store(false, Ordering::Relaxed);
            assert!(shown_within(2000));
            // Now it is hidden and takes nothing. The decoder goes on after a while, and does not wait for it any more.
            send();
            assert!(!shown_within(150) && shown_within(2000));
            for _ in 0..3 {
                send();
                assert!(shown_within(150), "each picture waits for a hidden window");
            }
            // It is there again.
            picture_waits.store(false, Ordering::Relaxed);
        }
        send();
        assert!(shown_within(2000));
        let ends = Instant::now();
        sender.close();
        worker.join().unwrap();
        assert!(ends.elapsed() < Duration::from_millis(200), "the end of a session does not wait for the window");
    }
    /// Four displays that begin at once and memory for one: the first one has to get all that it needs.
    #[test]
    fn displays_begin_one_after_the_other_and_wait_for_none_that_hangs() {
        let first = super::super::Beginning::wait().expect("no other test begins a display for so long");
        let began = Instant::now();
        let next = thread::spawn(move || super::super::Beginning::wait().map(|_| began.elapsed()));
        thread::sleep(Duration::from_millis(100));
        drop(first);
        let waited = next.join().unwrap().expect("its turn");
        assert!(waited >= Duration::from_millis(100) && waited < Duration::from_millis(450), "{waited:?}");
        // One that hangs has its turn for half a second.
        let hangs = super::super::Beginning::wait().unwrap();
        let began = Instant::now();
        assert!(super::super::Beginning::wait().is_none() && began.elapsed() >= Duration::from_millis(500));
        drop(hangs);
    }
}
