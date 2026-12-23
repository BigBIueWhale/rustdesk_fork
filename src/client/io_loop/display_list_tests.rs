//! Display lists and video frames, delivered through the viewer's own message handler.

use super::*;
use hbb_common::{
    cpace::{run_initiator, run_responder},
    tokio::net::{TcpListener, TcpStream},
};

type TestRemote = Remote<crate::flutter::FlutterHandler>;

fn displays(count: usize) -> PeerInfo {
    PeerInfo {
        displays: (0..count)
            .map(|index| DisplayInfo {
                x: index as i32 * 640,
                width: 640,
                height: 480,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

fn remote(display_count: usize) -> TestRemote {
    let handler = Session::<crate::flutter::FlutterHandler>::default();
    {
        let mut lc = handler.lc.write().unwrap();
        lc.version = hbb_common::get_version_number("1.4.7");
        lc.peer_info = Some(displays(display_count));
    }
    let (sender, receiver) = client::viewer_command_channel();
    let (refresh_sender, refresh) = viewer_video_refresh_channel();
    *handler.video_refresh_sender.write().unwrap() = Some(refresh_sender);
    let mut remote = Remote::new(handler, receiver, sender, refresh);
    remote.is_connected = true;
    remote.video_receipts = Some(VideoReceipts::Exact);
    remote.set_peer_info(&displays(display_count));
    remote.want_displays(&(0..display_count as i32).collect::<Vec<_>>());
    remote
}

async fn keyed_pair() -> (Stream, Stream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(TcpStream::connect(address), listener.accept());
    let mut viewer = Stream::from(client.unwrap(), address);
    let (mut host, _) = accepted.unwrap();
    let (initiator, responder) = tokio::join!(
        run_initiator(viewer.as_framed_tcp_mut().unwrap(), "display-list-test"),
        run_responder(&mut host, "display-list-test")
    );
    viewer.set_session_keys(initiator.unwrap());
    (viewer, Stream::keyed(host, address, responder.unwrap()))
}

/// Returns whether the session goes on after `message`.
async fn deliver(remote: &mut TestRemote, viewer: &mut Stream, message: &Message) -> bool {
    let bytes = message.write_to_bytes().unwrap();
    remote
        .handle_msg_from_peer(&bytes, std::time::Instant::now(), viewer, None)
        .await
}

fn display_list(count: usize) -> Message {
    let mut message = Message::new();
    message.set_peer_info(displays(count));
    message
}

fn frame(display: i32, generation: u64) -> Message {
    let (mut frame, _) = client::video_handler_tests::visible_and_hidden_frames();
    frame.display = display;
    frame.generation = generation;
    let mut message = Message::new();
    message.set_video_frame(frame);
    message
}

/// Returns the `(display, generation)` of every receipt sent since the last call.
async fn receipts(viewer: &mut Stream, host: &mut Stream) -> Vec<(i32, u64)> {
    let mut barrier = Message::new();
    barrier.set_test_delay(TestDelay {
        time: 371,
        ..Default::default()
    });
    viewer.send(&barrier).await.unwrap();
    viewer.flush_writer().await.unwrap();
    let mut receipts = Vec::new();
    loop {
        let bytes = host.next_timeout(2000).await.unwrap().unwrap();
        let message = Message::parse_from_bytes(&bytes).unwrap();
        if message == barrier {
            return receipts;
        }
        if let Some(message::Union::VideoFrameReceipt(receipt)) = message.union {
            // Without a generation it only tells what a decoder has taken.
            if receipt.generation != 0 {
                receipts.push((receipt.display, receipt.generation));
            }
        }
    }
}

/// Returns every frame request made since the last call.
fn requests(remote: &TestRemote) -> Vec<ViewerVideoRefreshRequest> {
    std::iter::from_fn(|| remote.video_refresh.try_recv()).collect()
}

#[tokio::test(flavor = "current_thread")]
async fn a_display_list_decides_which_displays_may_request_a_frame() {
    let (mut viewer, _host) = keyed_pair().await;
    let mut remote = remote(2);

    assert!(deliver(&mut remote, &mut viewer, &display_list(3)).await);
    remote
        .handler
        .refresh_video(2)
        .expect("an added display may request its first frame");
    assert_eq!(
        remote.video_refresh.try_recv(),
        Some(ViewerVideoRefreshRequest::Display(2))
    );

    // The host closes the connection on a request for a display it does not have.
    assert!(deliver(&mut remote, &mut viewer, &display_list(1)).await);
    remote
        .handler
        .refresh_video(2)
        .expect("the decoder of a removed display must not fail");
    assert_eq!(remote.video_refresh.try_recv(), None);

    // Without any display, such as while all monitors sleep, that includes display zero. Its video
    // is still accepted, and the list that brings it back makes up for the request.
    assert!(deliver(&mut remote, &mut viewer, &frame(0, 1)).await);
    assert!(deliver(&mut remote, &mut viewer, &display_list(0)).await);
    requests(&remote);
    assert!(deliver(&mut remote, &mut viewer, &frame(0, 2)).await);
    remote.handler.refresh_video(0).unwrap();
    assert_eq!(remote.video_refresh.try_recv(), None);
    assert!(deliver(&mut remote, &mut viewer, &display_list(1)).await);
    assert_eq!(requests(&remote), [ViewerVideoRefreshRequest::Display(0)]);
    remote.shutdown_workers().await;
}

#[tokio::test(flavor = "current_thread")]
async fn adding_and_removing_displays_reuses_the_same_decoders() {
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = remote(MAX_PEER_VIDEO_DISPLAYS);
    for display in 0..MAX_PEER_VIDEO_DISPLAYS as i32 {
        assert!(deliver(&mut remote, &mut viewer, &frame(display, 1)).await);
    }
    assert_eq!(remote.video_threads.len(), MAX_PEER_VIDEO_DISPLAYS);
    let decoders = |remote: &TestRemote| {
        (0..MAX_PEER_VIDEO_DISPLAYS)
            .map(|display| remote.video_threads[&display].frame_count.clone())
            .collect::<Vec<_>>()
    };
    let first = decoders(&remote);

    // Each round would retire fifteen decoders. The reaper queues 256 requests and aborts the
    // process when that is not enough.
    for round in 0..100 {
        assert!(deliver(&mut remote, &mut viewer, &display_list(1)).await);
        assert!(deliver(&mut remote, &mut viewer, &frame(15, 2 + round * 2)).await);
        assert!(
            deliver(
                &mut remote,
                &mut viewer,
                &display_list(MAX_PEER_VIDEO_DISPLAYS)
            )
            .await
        );
        assert!(deliver(&mut remote, &mut viewer, &frame(15, 3 + round * 2)).await);
        receipts(&mut viewer, &mut host).await;
    }

    assert_eq!(remote.video_threads.len(), MAX_PEER_VIDEO_DISPLAYS);
    for (before, after) in first.iter().zip(decoders(&remote)) {
        assert!(Arc::ptr_eq(before, &after), "a decoder was replaced");
    }
    assert!(remote
        .video_threads
        .values()
        .all(|thread| thread.media_thread.pending_frames().is_some()));
    remote.shutdown_workers().await;
    assert!(remote.video_threads.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_late_frame_of_a_removed_display_is_acknowledged() {
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = remote(3);
    for display in 0..2 {
        assert!(deliver(&mut remote, &mut viewer, &frame(display, 1)).await);
    }
    assert!(deliver(&mut remote, &mut viewer, &display_list(1)).await);
    receipts(&mut viewer, &mut host).await;

    // Display one has a decoder, display two never sent a frame.
    assert!(deliver(&mut remote, &mut viewer, &frame(1, 2)).await);
    assert!(deliver(&mut remote, &mut viewer, &frame(2, 1)).await);
    assert_eq!(receipts(&mut viewer, &mut host).await, [(1, 2), (2, 1)]);
    assert!(!remote.video_threads.contains_key(&2));

    // The decoder of display one asks for a frame in vain. No view has to select the display
    // again, so its return must make up for that. Display two has nothing to recover.
    requests(&remote);
    remote.handler.refresh_video(1).unwrap();
    assert!(!requests(&remote).contains(&ViewerVideoRefreshRequest::Display(1)));
    assert!(deliver(&mut remote, &mut viewer, &display_list(3)).await);
    let returned = requests(&remote);
    assert!(returned.contains(&ViewerVideoRefreshRequest::Display(1)));
    assert!(!returned.contains(&ViewerVideoRefreshRequest::Display(2)));

    // A display without a decoder starts normally when it returns.
    assert!(deliver(&mut remote, &mut viewer, &frame(2, 2)).await);
    assert!(remote.video_threads.contains_key(&2));
    assert_eq!(receipts(&mut viewer, &mut host).await, [(2, 2)]);

    // A display that was never announced still ends the session, without a receipt.
    assert!(!deliver(&mut remote, &mut viewer, &frame(3, 1)).await);
    assert!(receipts(&mut viewer, &mut host).await.is_empty());
    remote.shutdown_workers().await;
}
