use super::session_type_tests::{connection, connection_over, keyed_pair, keyed_pair_by, next_message};
use super::*;
use hbb_common::tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use video_service::{VideoFrameController, SHARED_VIDEO_TEST};

fn frame(source: VideoSource, display: usize, generation: u64, bytes: usize) -> VideoEgressFrame {
    let mut message = Message::new();
    message.set_video_frame(picture(display, generation, generation == 1, bytes));
    VideoEgressFrame {
        queued_at: Instant::now(),
        message: Arc::new(message),
        identity: VideoFrameIdentity { source, display, generation },
        independent: true,
        capture: None,
    }
}

fn picture(display: usize, generation: u64, key: bool, bytes: usize) -> VideoFrame {
    let mut video = VideoFrame { display: display as _, generation, ..Default::default() };
    video.set_vp9s(EncodedVideoFrames {
        frames: vec![EncodedVideoFrame { data: vec![7; bytes].into(), key, ..Default::default() }],
        ..Default::default()
    });
    video
}

fn receipt(display: i32, generation: u64) -> VideoFrameReceipt {
    VideoFrameReceipt { display, generation, ..Default::default() }
}

#[tokio::test]
async fn only_the_next_receipt_of_this_session_counts() {
    let (mut conn, _mailboxes, mut peer) = connection(5_500_001).await;
    let mut pictures = VideoDelivery::new(5_500_001);
    let camera = VideoSource::Camera(3);
    pictures.send(&frame(camera, 4, 63, 100), &mut conn.stream, 0).await.unwrap();
    // The question goes before the picture. Otherwise it would measure the picture as well.
    let question = next_message(&mut peer).await.unwrap();
    assert!(question.has_test_delay() && next_message(&mut peer).await.unwrap().has_video_frame());
    pictures.written().await.unwrap();
    for (source, receipt) in [
        (None, receipt(4, 63)),
        (Some(VideoSource::Monitor), receipt(4, 63)),
        (Some(VideoSource::Camera(0)), receipt(4, 63)),
        (Some(camera), receipt(-1, 63)),
        (Some(camera), receipt(4, 0)),
        (Some(camera), receipt(4, 62)),
        (Some(camera), receipt(4, 64)),
        (Some(camera), receipt(5, 63)),
    ] {
        assert!(!pictures.receipt(source, &receipt), "{:?} {:?}", source, receipt);
    }
    assert!(pictures.receipt(Some(camera), &receipt(4, 63)));
    assert!(!pictures.receipt(Some(camera), &receipt(4, 63)), "twice");
    let mut answer = question.test_delay().clone();
    answer.from_client = true;
    assert!(!pictures.answer(&answer), "a question of the viewer");
    answer.from_client = false;
    assert!(pictures.answer(&answer));
    assert!(!pictures.answer(&TestDelay { time: 1, ..Default::default() }), "a latency probe");
}

/// The next picture waits until the decoder has taken this one, also when it has arrived long ago.
#[tokio::test]
async fn a_picture_does_not_follow_one_that_waits_for_the_decoder() {
    let (mut conn, _mailboxes, mut peer) = connection(5_500_005).await;
    let mut pictures = VideoDelivery::new(5_500_005);
    let monitor = Some(VideoSource::Monitor);
    pictures.send(&frame(VideoSource::Monitor, 0, 7, 100), &mut conn.stream, 0).await.unwrap();
    let question = next_message(&mut peer).await.unwrap();
    pictures.written().await.unwrap();
    assert!(pictures.answer(question.test_delay()));
    let opens = |pictures: &VideoDelivery| pictures.pacer.opening(0, interval(), Instant::now()) == Opening::Now;
    let told = |generation, taken| VideoFrameReceipt { generation, taken, ..Default::default() };
    assert!(pictures.receipt(monitor, &told(7, 6)));
    assert!(!opens(&pictures));
    // Of another session, of another display, and of a former picture.
    pictures.receipt(Some(VideoSource::Camera(0)), &told(0, 7));
    pictures.receipt(monitor, &VideoFrameReceipt { display: 1, ..told(0, 7) });
    pictures.receipt(monitor, &told(0, 6));
    assert!(!opens(&pictures));
    assert!(!pictures.receipt(monitor, &told(0, 7)), "this is not the receipt of a picture");
    assert!(opens(&pictures));
}

#[tokio::test]
async fn a_clip_beside_the_pictures_is_noticed_and_not_measured() {
    let (mut peer, stream) = keyed_pair(hbb_common::cpace::MAX_SESSION_PACKET).await;
    let (mut conn, mailboxes) = connection_over(stream, 5_500_004);
    let mut pictures = VideoDelivery::new(5_500_004);
    let mut generation = 0;
    let mut asks = Vec::new();
    for other in [0, 3000, 100_000, 0, 0] {
        let mut misc = Misc::new();
        misc.set_chat_message(ChatMessage { text: "x".repeat(other), ..Default::default() });
        let mut message = Message::new();
        message.set_misc(misc);
        conn.stream.send(&message).await.unwrap();
        pictures.look(&mailboxes.rx_video, conn.stream.sent_bytes());
        generation += 1;
        let frame = frame(VideoSource::Monitor, 0, generation, 100);
        pictures.send(&frame, &mut conn.stream, 0).await.unwrap();
        pictures.written().await.unwrap();
        let mut asked = false;
        loop {
            let message = next_message(&mut peer).await.unwrap();
            if message.has_test_delay() {
                assert!(pictures.answer(message.test_delay()));
                asked = true;
            }
            if message.has_video_frame() {
                assert!(pictures.receipt(Some(VideoSource::Monitor), &receipt(0, generation)));
                break;
            }
        }
        asks.push(asked);
    }
    // It asks at the beginning, not again for a key or a probe, then whether the large message has arrived. The way itself is
    // known for a second.
    assert_eq!(asks, [true, false, true, false, false]);
}

/// Nobody will ever say that a lost picture has arrived. The capture waited three seconds for that, and only then came the first
/// picture after an outage.
#[tokio::test]
async fn after_a_move_the_capture_goes_on_at_once_and_with_a_key_frame() {
    use super::super::peer_display_tests::{server, Capture};
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    const DISPLAY: usize = 262;
    let ms = Duration::from_millis;
    // One was sent, and one waits. Or the wish for a key frame came too late for the next one.
    for (id, waits, is_late, others) in
        [(5_500_006, false, false, false), (5_500_007, true, false, false), (5_500_008, false, true, false), (5_500_009, true, true, true)]
    {
        let (server, service, _) = server(DISPLAY as i32);
        let _capture = Capture::new(service.name());
        _capture.fails(false);
        let (mut conn, mailboxes, _peer) = connection(id).await;
        let mut mailbox = mailboxes.rx_video;
        let mut remote = raii::AuthedConnID::published_for_test(id, AuthConnType::Remote);
        remote.open_video_peer(None);
        conn.server = Arc::downgrade(&server);
        conn.authorized = true;
        conn.enter_registry(remote);
        crate::server::Service::on_subscribe(&service, conn.inner.clone());
        let controller = VideoFrameController::new(VideoSource::Monitor, DISPLAY).unwrap();
        let mut pictures = VideoDelivery::new(id);
        let viewers = if others { HashSet::from([id, id + 100]) } else { HashSet::from([id]) };
        let make = |generation: u64, inner: &ConnInner| {
            controller.prepare(&viewers, generation).unwrap();
            let mut message = Message::new();
            message.set_video_frame(picture(DISPLAY, generation, generation == 1, 100));
            inner.send_video_frame(Arc::new(message), VideoSource::Monitor, DISPLAY, generation);
        };
        let wants_key_frame = || service.is_option_true(video_service::OPTION_KEY_FRAME);
        make(1, &conn.inner);
        let Some(VideoEgressItem::Frame(first)) = pictures.take(&mut mailbox) else { panic!("no picture") };
        pictures.send(&first, &mut conn.stream, 0).await.unwrap();
        if waits {
            make(2, &conn.inner);
        }
        assert!(!controller.wait_for_progress(Duration::ZERO, ms(20)), "the viewer still has to take it");

        assert!(conn.begin_pictures_anew(&mut pictures, &mut mailbox));
        assert!(controller.wait_for_progress(ms(300), ms(20)), "waits={waits}: the capture waits for a lost picture");
        assert!(wants_key_frame() && !service.is_option_true(video_service::OPTION_REFRESH), "nobody else gets a new capture");
        if is_late {
            make(3, &conn.inner);
            assert!(!controller.wait_for_progress(Duration::ZERO, ms(20)));
            service.set_option_bool(video_service::OPTION_KEY_FRAME, false);
            let Some(VideoEgressItem::RefreshRequired { display }) = pictures.take(&mut mailbox) else { panic!("it was sent") };
            assert!(conn.go_on_with_a_key_frame(display));
            assert!(wants_key_frame() && controller.wait_for_progress(ms(300), ms(20)), "the capture waits for a dropped picture");
        }
    }
}

/// Listens for one connection and carries it to `host`. In each direction it takes everything at once, as the buffers of a
/// network do, lets `speed` bytes per second through, and delivers them after `delay`.
async fn line(host: SocketAddr, delay: Duration, speed: f64) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (viewer, host) = (listener.accept().await.unwrap().0, TcpStream::connect(host).await.unwrap());
        for socket in [&viewer, &host] {
            // Otherwise each picture waits 40 ms for an acknowledgement.
            socket.set_nodelay(true).unwrap();
        }
        let ((from_viewer, to_viewer), (from_host, to_host)) = (viewer.into_split(), host.into_split());
        for (mut from, mut to) in [(from_viewer, to_host), (from_host, to_viewer)] {
            let (taken, mut waiting) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                let mut free = Instant::now();
                loop {
                    let mut bytes = vec![0; 1500];
                    match from.read(&mut bytes).await {
                        Ok(length) if length > 0 => bytes.truncate(length),
                        _ => return,
                    }
                    free = free.max(Instant::now()) + Duration::from_secs_f64(bytes.len() as f64 / speed);
                    if taken.send((free + delay, bytes)).is_err() {
                        return;
                    }
                }
            });
            tokio::spawn(async move {
                while let Some((arrival, bytes)) = waiting.recv().await {
                    time::sleep_until(arrival).await;
                    if to.write_all(&bytes).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    address
}

/// Which receipts a viewer sends.
#[derive(PartialEq)]
enum Viewer {
    Present,
    /// Up to 1.4.7-hardened.6. It sends none, and returns each `TestDelay` as all viewers do.
    Old,
}

/// What the viewer got of each display from the third second on: pictures per second, and the usual age in milliseconds.
async fn watch(
    id: i32,
    viewer: Viewer,
    first_display: usize,
    displays: usize,
    delay: Duration,
    speed: f64,
    bytes: usize,
) -> Vec<(f64, u128)> {
    const SECONDS: f64 = 4.0;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = line(listener.local_addr().unwrap(), delay, speed).await;
    let (mut peer, stream) = keyed_pair_by(listener, address, hbb_common::cpace::MAX_SESSION_PACKET).await;
    let (mut conn, mailboxes) = connection_over(stream, id);
    conn.authorized = true;
    if viewer == Viewer::Present {
        conn.lr.video_frame_receipt_version = VIDEO_FRAME_RECEIPT_VERSION;
    }
    let mut remote = raii::AuthedConnID::published_for_test(id, AuthConnType::Remote);
    // The rate control takes part, as in every session with pictures.
    remote.open_video_peer(None);
    conn.enter_registry(remote);
    let subscriber = conn.inner.clone();
    let cancellation = hbb_common::tokio_util::sync::CancellationToken::new();
    let host = tokio::spawn(conn.serve(mailboxes, address, cancellation.clone()));

    // A capture and encoder for each display, paced like those of the video service.
    let captured = Arc::new(StdMutex::new(HashMap::new()));
    let ends = Arc::new(AtomicBool::new(false));
    let captures: Vec<_> = (first_display..first_display + displays)
        .map(|display| {
            let (captured, ends, subscriber) = (captured.clone(), ends.clone(), subscriber.clone());
            std::thread::spawn(move || {
                let service = crate::server::GenericService::new(format!("picture-test-{display}"), false);
                crate::server::Service::on_subscribe(&service, subscriber);
                let controller = VideoFrameController::new(VideoSource::Monitor, display).unwrap();
                let mut first = true;
                while !ends.load(Ordering::SeqCst) {
                    let began = Instant::now();
                    controller.reset();
                    let mut message = Message::new();
                    message.set_video_frame(picture(display, 0, std::mem::take(&mut first), bytes));
                    service
                        .send_video_frame_with_targets(message, VideoSource::Monitor, display, |viewers, generation| {
                            captured.lock().unwrap().insert((display, generation), began);
                            controller.prepare(viewers, generation)
                        })
                        .unwrap();
                    while !controller.wait_for_progress(Duration::from_millis(100), Duration::ZERO) && !ends.load(Ordering::SeqCst) {}
                    std::thread::sleep(Duration::from_millis(33).saturating_sub(began.elapsed()));
                }
            })
        })
        .collect();

    let began = Instant::now();
    let mut ages = vec![Vec::new(); displays];
    while began.elapsed().as_secs_f64() < 2.0 + SECONDS {
        let bytes = time::timeout(Duration::from_secs(5), peer.next()).await.expect("a picture").unwrap().unwrap();
        let mut message = Message::parse_from_bytes(&bytes).unwrap();
        match message.union.take() {
            Some(message::Union::VideoFrame(frame)) => {
                let display = frame.display as usize;
                let age = captured.lock().unwrap()[&(display, frame.generation)].elapsed();
                if began.elapsed().as_secs_f64() >= 2.0 {
                    ages[display - first_display].push(age.as_millis());
                }
                if viewer == Viewer::Present {
                    message.set_video_frame_receipt(receipt(frame.display, frame.generation));
                    peer.send(&message).await.unwrap();
                }
            }
            Some(message::Union::TestDelay(question)) => {
                message.set_test_delay(question);
                peer.send(&message).await.unwrap();
            }
            other => panic!("the host sent {other:?}"),
        }
    }
    ends.store(true, Ordering::SeqCst);
    cancellation.cancel();
    drop(peer);
    time::timeout(Duration::from_secs(10), host).await.expect("the session ends").unwrap();
    for capture in captures {
        capture.join().unwrap();
    }
    ages.iter_mut()
        .map(|ages| {
            ages.sort_unstable();
            (ages.len() as f64 / SECONDS, ages.get(ages.len() / 2).copied().unwrap_or(u128::MAX))
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_far_viewer_gets_every_picture_of_two_displays() {
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    // 80 ms there and back. One picture per round trip would be six per second for each display. The computer that runs this
    // may be busy, so the exact limits are those of the simulated line (`frame_pacer`).
    for (id, viewer) in [(5_500_002, Viewer::Present), (5_500_005, Viewer::Old)] {
        for (rate, age) in watch(id, viewer, 240, 2, Duration::from_millis(40), 12_500_000.0, 10_000).await {
            assert!(rate >= 15.0 && age <= 80 + 150, "{}: {} pictures per second, {} ms old", id, rate, age);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_line_does_not_make_the_picture_old() {
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    // The line needs 80 ms for a picture, so it carries twelve of the thirty that the encoder could make.
    let seen = watch(5_500_003, Viewer::Present, 250, 1, Duration::from_millis(40), 125_000.0, 10_000).await;
    let (rate, age) = seen[0];
    assert!(rate >= 8.0 && age <= 40 + 80 + 150, "{} pictures per second, {} ms old", rate, age);
}

/// Files that the viewer sends hold up its answers. Then a probe says nothing about the way of the pictures.
#[test]
fn an_upload_is_noticed_and_the_rate_does_not_follow_its_delay() {
    let mut delivery = VideoDelivery::new(1);
    delivery.has_arrived(200);
    assert!(delivery.beside_other_data().0.is_none(), "keys and answers are small");
    let before = Instant::now();
    delivery.has_arrived(32 * 1024);
    let (last, beside) = delivery.beside_other_data();
    assert!(last.map_or(false, |last| last >= before));
    assert_eq!((beside.held_back, beside.share, beside.rate), (0.0, 0.0, None));
}
