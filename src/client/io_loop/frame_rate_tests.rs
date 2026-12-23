use super::*;
use crate::{
    client::{video_mailbox, VideoFrameAdmission, VideoMailboxReceiver},
    viewer_pipeline_smoke_tests::ViewerPipelineUi,
};
use hbb_common::futures::FutureExt;

/// A viewer whose decoders take nothing, so what waits for them stays as it is.
struct Viewer {
    remote: Remote<ViewerPipelineUi>,
    refreshes: ViewerVideoRefreshReceiver,
    decoders: Vec<VideoMailboxReceiver>,
}

impl Viewer {
    /// The owner wants 20 pictures a second, and `asked` is what the host was asked for last.
    fn new(asked: Option<usize>, displays: usize) -> Self {
        let handler = Session::<ViewerPipelineUi>::default();
        let (refresh_sender, refreshes) = viewer_video_refresh_channel();
        *handler.video_refresh_sender.write().unwrap() = Some(refresh_sender);
        {
            let mut config = handler.lc.write().unwrap();
            config.version = hbb_common::get_version_number("1.4.7");
            *config.custom_fps.lock().unwrap() = Some(20);
            config.last_auto_fps = asked;
            config.peer_info = Some(PeerInfo { displays: vec![Default::default(); displays], ..Default::default() });
        }
        let (sender, receiver) = client::viewer_command_channel();
        let (_, unused) = viewer_video_refresh_channel();
        Self { remote: Remote::new(handler, receiver, sender, unused), refreshes, decoders: Vec::new() }
    }

    /// A display whose decoder is `speed` pictures a second fast, with `waiting` pictures in front of it.
    fn show(&mut self, display: usize, speed: Option<usize>, waiting: usize) {
        let (mailbox, decoder) = video_mailbox();
        let thread = OwnedVideoThread::new("frame rate test", mailbox, std::thread::spawn(|| {}));
        for index in 0..waiting {
            let frame = VideoFrame { display: display as _, ..Default::default() };
            assert!(matches!(thread.admit_received_frame(frame, index == 0, std::time::Instant::now()),
                VideoFrameAdmission::Queued));
        }
        self.decoders.push(decoder);
        self.remote.video_threads.insert(display, VideoThread {
            media_thread: thread,
            decode_fps: Arc::new(RwLock::new(speed)),
            frame_count: Default::default(),
            fps_control: Default::default(),
            picture: Default::default(),
            next_try: None,
        });
    }

    fn waiting(&self, display: usize) -> Option<usize> {
        self.remote.video_threads[&display].media_thread.pending_frames()
    }

    /// One tick, in which a picture of each of these displays was shown.
    fn tick(&mut self, shown: &[usize]) -> bool {
        self.remote.fps_control(shown.iter().map(|display| (*display, 1)).collect())
    }

    fn asked(&self) -> Option<usize> {
        self.remote.handler.lc.read().unwrap().last_auto_fps
    }

    /// What the host was asked for since the last time.
    fn requests(&mut self) -> Vec<i32> {
        let mut rates = Vec::new();
        while let Some(command) = self.remote.receiver.recv().now_or_never().flatten() {
            let Ok(Data::Message(message)) = command else { panic!("something else was sent") };
            rates.push(message.misc().option().custom_fps);
        }
        rates
    }

    fn refreshed(&self) -> Vec<usize> {
        std::iter::from_fn(|| self.refreshes.try_recv())
            .map(|request| match request {
                ViewerVideoRefreshRequest::KeyFrame(display) => display,
                other => panic!("only the display with a backlog needs a new picture, and not {other:?}"),
            })
            .collect()
    }
}

#[tokio::test]
async fn a_viewer_that_cannot_follow_never_asks_for_more_pictures() {
    for (asked, speed, waiting, expected) in
        [(1, 3, 2, 1), (1, 4, 3, 1), (3, 10, 6, 3), (8, 10, 6, 8), (15, 10, 6, 9), (15, 8, 8, 3)]
    {
        let mut viewer = Viewer::new(Some(asked), 1);
        viewer.show(0, Some(speed), waiting);
        assert!(viewer.tick(&[0]));
        let requests = if expected == asked { vec![] } else { vec![expected as i32] };
        assert_eq!((viewer.asked(), viewer.requests()), (Some(expected), requests), "{asked} {speed} {waiting}");

        // When it follows again for four ticks, the host may send as many as the owner wants.
        viewer.show(0, Some(100), 0);
        for _ in 0..4 {
            assert!(viewer.tick(&[0]));
        }
        assert_eq!((viewer.asked(), viewer.requests()), (Some(20), vec![20]));
    }
}

#[tokio::test]
async fn the_slowest_display_with_a_known_speed_decides() {
    for (measured, unknown) in [(0, 1), (1, 0)] {
        for (asked, speed, waiting, expected) in [(None, 100, 0, 20), (Some(20), 5, 8, 2), (Some(2), 100, 0, 20)] {
            let mut viewer = Viewer::new(asked, 2);
            viewer.show(measured, Some(speed), waiting);
            viewer.show(unknown, None, 0);
            for _ in 0..4 {
                assert!(viewer.tick(&[measured]));
            }
            assert_eq!((viewer.asked(), viewer.requests()), (Some(expected), vec![expected as i32]));
            // Pictures that are late are left out, and a complete one is asked for.
            assert_eq!(viewer.refreshed(), if waiting > 0 { vec![measured] } else { vec![] });
            assert_eq!(viewer.waiting(measured), Some(0));
        }
    }
    let mut viewer = Viewer::new(Some(20), 2);
    viewer.show(0, None, 0);
    assert!(viewer.tick(&[0]));
    assert_eq!((viewer.asked(), viewer.requests()), (Some(20), vec![]));
    viewer.show(0, Some(100), 0);
    viewer.show(1, Some(5), 8);
    assert!(viewer.tick(&[0, 1]));
    assert_eq!((viewer.asked(), viewer.requests(), viewer.refreshed()), (Some(2), vec![2], vec![1]));
}

#[tokio::test]
async fn a_rate_that_could_not_be_asked_for_is_not_taken_for_granted() {
    let mut viewer = Viewer::new(Some(20), 1);
    viewer.show(0, Some(10), 6);
    drop(std::mem::replace(&mut viewer.remote.receiver, client::viewer_command_channel().1));
    assert!(!viewer.tick(&[0]));
    assert_eq!((viewer.asked(), viewer.refreshed()), (Some(20), vec![]));

    let mut viewer = Viewer::new(Some(20), 1);
    viewer.show(0, Some(10), 6);
    viewer.decoders.clear();
    assert!(!viewer.tick(&[0]));
    assert_eq!((viewer.asked(), viewer.requests()), (Some(20), vec![]));
    assert_eq!(viewer.remote.handler.ui_handler.take_errors().len(), 1);
}

/// A newer host limits the rate by itself, much faster than this.
#[tokio::test]
async fn a_host_that_knows_the_decoder_is_not_asked_for_less() {
    let mut viewer = Viewer::new(None, 1);
    viewer.remote.video_receipts = Some(VideoReceipts::Exact);
    viewer.show(0, Some(5), 6);
    for _ in 0..5 {
        assert!(viewer.tick(&[0]));
    }
    assert_eq!((viewer.asked(), viewer.requests(), viewer.refreshed()), (None, vec![], vec![]));
}

#[tokio::test]
async fn a_decoder_that_hangs_is_replaced_a_few_times() {
    let mut viewer = Viewer::new(Some(20), 1);
    let now = std::time::Instant::now();
    for hung in 1..=3 {
        viewer.show(0, Some(20), 1);
        viewer.remote.replace_hung_decoders(now + Duration::from_secs(5));
        assert!(viewer.remote.video_threads.contains_key(&0), "it is only slow");
        viewer.remote.replace_hung_decoders(now + Duration::from_secs(15));
        assert!(!viewer.remote.video_threads.contains_key(&0));
        assert_eq!((viewer.remote.hung_decoders, viewer.refreshed()), (hung, vec![0]));
    }
    // Nothing waits for this one, so it does not hang.
    viewer.show(0, Some(20), 0);
    viewer.remote.replace_hung_decoders(now + Duration::from_secs(1000));
    assert!(viewer.remote.video_threads.contains_key(&0));
    viewer.show(0, Some(20), 1);
    for _ in 0..3 {
        viewer.remote.replace_hung_decoders(now + Duration::from_secs(1000));
    }
    assert!(viewer.remote.video_threads.contains_key(&0));
    let reason = viewer.remote.video_threads[&0].picture.reason.lock().unwrap().clone().unwrap();
    assert!(reason.contains("hangs again and again"));
    // A new picture would not help, so the other viewers of that computer are left in peace.
    viewer.remote.want_displays(&[0]);
    viewer.remote.has_shown_pictures = true;
    viewer.remote.is_connected = true;
    viewer.refreshed();
    for seconds in 1000..1200 {
        viewer.remote.tell_missing_pictures(now + Duration::from_secs(seconds));
    }
    assert!(viewer.refreshed().is_empty());
    assert!(viewer.remote.handler.ui_handler.picture_notes.lock().unwrap()[&0].contains("hangs again and again"));
}
