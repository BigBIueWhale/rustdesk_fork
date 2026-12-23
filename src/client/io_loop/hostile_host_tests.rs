//! The viewer's loop driven by a host that sends whatever it likes.

use super::*;
use clipboard::platform::unix::{serv_files::list_local_files, FILEDESCRIPTOR_FORMAT_ID};
use hbb_common::{
    cpace::{run_initiator, run_responder},
    tokio::net::{TcpListener, TcpStream},
};

type TestRemote = Remote<crate::viewer_pipeline_smoke_tests::ViewerPipelineUi>;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "hostile-host-{}-{:016x}",
            std::process::id(),
            hbb_common::rand::random::<u64>()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn remote(conn_type: ConnType) -> TestRemote {
    let handler = Session::<crate::viewer_pipeline_smoke_tests::ViewerPipelineUi>::default();
    {
        let mut lc = handler.lc.write().unwrap();
        lc.conn_type = conn_type;
        lc.version = hbb_common::get_version_number("1.4.7");
        lc.get_config().enable_file_copy_paste.v = true;
    }
    for permission in [
        &handler.server_keyboard_enabled,
        &handler.server_file_transfer_enabled,
        &handler.server_clipboard_enabled,
    ] {
        *permission.write().unwrap() = true;
    }
    let (sender, receiver) = client::viewer_command_channel();
    let (_, refresh) = viewer_video_refresh_channel();
    let mut remote = Remote::new(handler, receiver, sender, refresh);
    remote.is_connected = true;
    remote
}

async fn keyed_pair() -> (Stream, Stream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(TcpStream::connect(address), listener.accept());
    let mut viewer = Stream::from(client.unwrap(), address);
    let (mut host, _) = accepted.unwrap();
    let (initiator, responder) = tokio::join!(
        run_initiator(viewer.as_framed_tcp_mut().unwrap(), "hostile-host-test"),
        run_responder(&mut host, "hostile-host-test")
    );
    viewer.set_session_keys(initiator.unwrap());
    (viewer, Stream::keyed(host, address, responder.unwrap()))
}

/// Delivers `message` from the host and returns everything the viewer sent back.
async fn exchange(
    remote: &mut TestRemote,
    viewer: &mut Stream,
    host: &mut Stream,
    message: &Message,
) -> Vec<Message> {
    let bytes = message.write_to_bytes().unwrap();
    assert!(
        remote
            .handle_msg_from_peer(&bytes, std::time::Instant::now(), viewer, None)
            .await
    );
    // As the loop does between other messages.
    while !remote.clips_out.is_empty() {
        let part = remote.clips_out.next(&viewer.signals()).await.unwrap();
        remote.clips_out.send(&part, viewer).await.unwrap();
    }
    let mut barrier = Message::new();
    barrier.set_test_delay(TestDelay {
        time: 371,
        ..Default::default()
    });
    viewer.send(&barrier).await.unwrap();
    viewer.flush_writer().await.unwrap();
    let mut sent = Vec::new();
    loop {
        let bytes = host.next_timeout(2000).await.unwrap().unwrap();
        let received = Message::parse_from_bytes(&bytes).unwrap();
        if received == barrier {
            return sent;
        }
        sent.push(received);
    }
}

fn clip(clip: clipboard::ClipboardFile) -> Message {
    crate::clipboard_file::clip_2_msg(clip)
}

fn list_request() -> Message {
    clip(clipboard::ClipboardFile::FormatDataRequest {
        requested_format_id: FILEDESCRIPTOR_FORMAT_ID,
    })
}

fn refused_list() -> Message {
    clip(clipboard::ClipboardFile::FormatDataResponse {
        msg_flags: 2,
        format_data: Vec::new(),
    })
}

fn listing(id: i32, names: &[&str]) -> Message {
    let mut response = FileResponse::new();
    response.set_dir(FileDirectory {
        id,
        path: "/srv".to_owned(),
        entries: names
            .iter()
            .map(|name| FileEntry {
                name: (*name).to_owned(),
                entry_type: FileType::File.into(),
                size: 1,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    });
    let mut message = Message::new();
    message.set_file_response(response);
    message
}

#[tokio::test(flavor = "current_thread")]
async fn copied_files_answer_only_an_open_remote_session() {
    let _turn = crate::clipboard::file_exchange_tests::ROUTES
        .lock()
        .unwrap();
    let fixture = Fixture::new();
    let copied = fixture.0.join("copied");
    std::fs::write(&copied, b"copied").unwrap();
    let (mut viewer, mut host) = keyed_pair().await;

    let close: [(ConnType, fn(&mut TestRemote), bool); 7] = [
        (ConnType::FILE_TRANSFER, |_| {}, false),
        (ConnType::VIEW_CAMERA, |_| {}, false),
        (ConnType::TERMINAL, |_| {}, false),
        (
            ConnType::DEFAULT_CONN,
            |remote| {
                let mut lc = remote.handler.lc.write().unwrap();
                lc.get_config().view_only.v = true;
            },
            true,
        ),
        (
            ConnType::DEFAULT_CONN,
            |remote| {
                let mut lc = remote.handler.lc.write().unwrap();
                lc.get_config().enable_file_copy_paste.v = false;
            },
            true,
        ),
        (
            ConnType::DEFAULT_CONN,
            |remote| *remote.handler.server_file_transfer_enabled.write().unwrap() = false,
            true,
        ),
        (
            ConnType::DEFAULT_CONN,
            |remote| remote.is_connected = false,
            true,
        ),
    ];
    for (conn_type, close, answered) in close {
        let mut remote = remote(conn_type);
        // Only a remote session owns a route. Giving every type one shows the session gate itself.
        let (conn_id, _receiver, _route) = clipboard::register_cliprdr_viewer("hostile-host");
        remote.client_conn_id = conn_id;
        clipboard::announce_files_to_viewers(
            list_local_files(&[copied.to_string_lossy().into_owned()]).unwrap(),
            unix_file_clip::get_format_list(),
        );
        close(&mut remote);
        let sent = exchange(&mut remote, &mut viewer, &mut host, &list_request()).await;
        let expected = if answered {
            vec![refused_list()]
        } else {
            Vec::new()
        };
        assert_eq!(sent, expected, "{conn_type:?}");
    }

    let mut remote = remote(ConnType::DEFAULT_CONN);
    let (conn_id, _receiver, _route) = clipboard::register_cliprdr_viewer("hostile-host");
    remote.client_conn_id = conn_id;
    let sent = exchange(&mut remote, &mut viewer, &mut host, &list_request()).await;
    assert_eq!(
        sent,
        [refused_list()],
        "nothing was copied during this session"
    );
    clipboard::announce_files_to_viewers(
        list_local_files(&[copied.to_string_lossy().into_owned()]).unwrap(),
        unix_file_clip::get_format_list(),
    );
    let sent = exchange(&mut remote, &mut viewer, &mut host, &list_request()).await;
    assert_eq!(sent.len(), 1);
    assert_ne!(sent[0], refused_list());

    // Switching the option off and on again needs no second copy, but the host has to ask again.
    let read = clip(clipboard::ClipboardFile::FileContentsRequest {
        stream_id: 7,
        list_index: 0,
        dw_flags: 1,
        n_position_low: 0,
        n_position_high: 0,
        cb_requested: 8,
        have_clip_data_id: false,
        clip_data_id: 0,
    });
    let refused_read = clip(clipboard::ClipboardFile::FileContentsResponse {
        msg_flags: 2,
        stream_id: 7,
        requested_data: Vec::new(),
    });
    let sent = exchange(&mut remote, &mut viewer, &mut host, &read).await;
    assert_eq!(sent.len(), 1);
    assert_ne!(sent[0], refused_read);
    switch_file_clipboard(&remote, false);
    switch_file_clipboard(&remote, true);
    let sent = exchange(&mut remote, &mut viewer, &mut host, &read).await;
    assert_eq!(sent, [refused_read]);
    let sent = exchange(&mut remote, &mut viewer, &mut host, &list_request()).await;
    assert_eq!(sent.len(), 1);
    assert_ne!(sent[0], refused_list());
}

#[tokio::test(flavor = "current_thread")]
async fn files_copied_too_early_are_announced_once_as_soon_as_the_host_may_know() {
    let _turn = crate::clipboard::file_exchange_tests::ROUTES
        .lock()
        .unwrap();
    let close: [fn(&mut TestRemote, bool); 2] = [
        |remote, closed| remote.is_connected = !closed,
        |remote, closed| switch_file_clipboard(remote, !closed),
    ];
    let unrelated = clip(clipboard::ClipboardFile::FormatListResponse { msg_flags: 1 });
    for close in close {
        let (mut viewer, mut host) = keyed_pair().await;
        let mut remote = remote(ConnType::DEFAULT_CONN);
        let (conn_id, _receiver, _route) = clipboard::register_cliprdr_viewer("hostile-host");
        remote.client_conn_id = conn_id;

        close(&mut remote, true);
        for name in ["older", "newer"] {
            let copied = clipboard::ClipboardFile::FormatList {
                format_list: vec![(FILEDESCRIPTOR_FORMAT_ID, name.to_owned())],
            };
            remote.handle_local_clipboard_msg(&mut viewer, copied).await;
        }
        remote.announce_waiting_files(&mut viewer).await;
        close(&mut remote, false);
        remote.announce_waiting_files(&mut viewer).await;
        let sent = exchange(&mut remote, &mut viewer, &mut host, &unrelated).await;
        assert!(sent.is_empty(), "{sent:?}");

        tokio::time::sleep(Duration::from_millis(550)).await;
        for expected in [1, 0] {
            remote.announce_waiting_files(&mut viewer).await;
            let sent = exchange(&mut remote, &mut viewer, &mut host, &unrelated).await;
            assert_eq!(sent.len(), expected);
            for message in sent {
                assert_eq!(
                    message,
                    clip(clipboard::ClipboardFile::FormatList {
                        format_list: vec![(FILEDESCRIPTOR_FORMAT_ID, "newer".to_owned())],
                    })
                );
            }
        }

        // Text that was copied after the files is what the host keeps.
        close(&mut remote, true);
        let copied = clipboard::ClipboardFile::FormatList {
            format_list: vec![(FILEDESCRIPTOR_FORMAT_ID, "older".to_owned())],
        };
        remote.handle_local_clipboard_msg(&mut viewer, copied).await;
        let mut text = Message::new();
        text.set_clipboard(Clipboard {
            content: b"text".to_vec().into(),
            ..Default::default()
        });
        remote.send_clip(text.clone(), &mut viewer).await.unwrap();
        close(&mut remote, false);
        remote.announce_waiting_files(&mut viewer).await;
        tokio::time::sleep(Duration::from_millis(550)).await;
        remote.announce_waiting_files(&mut viewer).await;
        let sent = exchange(&mut remote, &mut viewer, &mut host, &unrelated).await;
        assert_eq!(sent, [text]);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_paste_works_after_an_earlier_one_met_the_option_switched_off() {
    let _turn = crate::clipboard::file_exchange_tests::ROUTES
        .lock()
        .unwrap();
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = remote(ConnType::DEFAULT_CONN);
    let (conn_id, mut receiver, _route) = clipboard::register_cliprdr_viewer("hostile-host");
    remote.client_conn_id = conn_id;
    let answer = clipboard::ClipboardFile::FormatDataResponse {
        msg_flags: 2,
        format_data: Vec::new(),
    };
    let unrelated = clip(clipboard::ClipboardFile::FormatListResponse { msg_flags: 1 });

    for sent_in_time in [true, false] {
        let request = queued_list_request(conn_id, &mut receiver).await;
        if sent_in_time {
            remote
                .handle_local_clipboard_msg(&mut viewer, request)
                .await;
            switch_file_clipboard(&remote, false);
            let late = clip(answer.clone());
            let sent = exchange(&mut remote, &mut viewer, &mut host, &late).await;
            assert_eq!(sent, [list_request()]);
        } else {
            switch_file_clipboard(&remote, false);
            remote
                .handle_local_clipboard_msg(&mut viewer, request)
                .await;
            let sent = exchange(&mut remote, &mut viewer, &mut host, &unrelated).await;
            assert!(sent.is_empty(), "{sent:?}");
        }

        switch_file_clipboard(&remote, true);
        let request = queued_list_request(conn_id, &mut receiver).await;
        remote
            .handle_local_clipboard_msg(&mut viewer, request)
            .await;
        let sent = exchange(&mut remote, &mut viewer, &mut host, &unrelated).await;
        assert_eq!(sent, [list_request()]);
        assert!(
            clipboard::admit_peer_message(conn_id, &answer).is_ok(),
            "sent in time: {sent_in_time}"
        );
        assert!(clipboard::admit_peer_message(conn_id, &answer).is_err());
    }
}

/// What a local paste leaves for the session loop to send.
async fn queued_list_request(
    conn_id: i32,
    receiver: &mut clipboard::ClipboardFileEgressReceiver,
) -> clipboard::ClipboardFile {
    let request = clipboard::ClipboardFile::FormatDataRequest {
        requested_format_id: FILEDESCRIPTOR_FORMAT_ID,
    };
    clipboard::send_data(conn_id, request).unwrap();
    match receiver.recv().await {
        Some(clipboard::ClipboardFileEgressItem::Message(request)) => request,
        _ => panic!("the request was not queued"),
    }
}

fn switch_file_clipboard(remote: &TestRemote, enabled: bool) {
    {
        let mut lc = remote.handler.lc.write().unwrap();
        lc.get_config().enable_file_copy_paste.v = enabled;
    }
    let value = if enabled {
        BoolOption::Yes
    } else {
        BoolOption::No
    };
    let mut option = Misc::new();
    option.set_option(OptionMessage {
        enable_file_transfer: value.into(),
        ..Default::default()
    });
    let mut message = Message::new();
    message.set_misc(option);
    remote.apply_clipboard_options(&message);
}

/// The answer to a login, with sixteen displays.
fn login(current_display: i32) -> Message {
    login_of(VIDEO_FRAME_RECEIPT_VERSION, current_display)
}

fn login_of(receipts: u32, current_display: i32) -> Message {
    let display = DisplayInfo {
        width: 640,
        height: 480,
        ..Default::default()
    };
    let mut response = LoginResponse::new();
    response.set_peer_info(PeerInfo {
        version: "1.4.7".to_owned(),
        displays: vec![display; 16],
        current_display,
        video_frame_receipt_version: receipts,
        ..Default::default()
    });
    let mut message = Message::new();
    message.set_login_response(response);
    message
}

/// A host up to 1.4.7-hardened.6 gives its pictures no number, and sends the next one when it hears that one has
/// arrived. A host that says it knows the numbers must give one.
#[tokio::test(flavor = "current_thread")]
async fn the_pictures_of_an_old_host_are_shown_and_confirmed_as_it_knows_it() {
    use crate::viewer_pipeline_smoke_tests::ViewerPipelineUi;

    let (picture, _) = client::video_handler_tests::visible_and_hidden_frames();
    let mut frame = Message::new();
    frame.set_video_frame(VideoFrame { display: 1, generation: 0, ..picture });
    for (receipts, is_shown) in [(0, true), (VIDEO_FRAME_RECEIPT_VERSION, false)] {
        let (mut viewer, mut host) = keyed_pair().await;
        let mut handler = Session::<ViewerPipelineUi>::default();
        handler.ui_handler = ViewerPipelineUi::with_display_count(16);
        handler.lc.write().unwrap().conn_type = ConnType::DEFAULT_CONN;
        let (sender, receiver) = client::viewer_command_channel();
        let (_, refresh) = viewer_video_refresh_channel();
        let mut remote = Remote::new(handler, receiver, sender, refresh);
        let now = std::time::Instant::now();
        let login = login_of(receipts, 1).write_to_bytes().unwrap();
        assert!(remote.handle_msg_from_peer(&login, now, &mut viewer, None).await);
        let frame = frame.write_to_bytes().unwrap();
        for _ in 0..3 {
            let goes_on = remote.handle_msg_from_peer(&frame, now, &mut viewer, None).await;
            assert_eq!(goes_on, is_shown);
        }
        assert_eq!(remote.video_threads.contains_key(&1), is_shown);
        let mut confirmed = 0;
        while let Ok(Some(Ok(bytes))) = time::timeout(Duration::from_millis(200), host.next()).await {
            let message = Message::parse_from_bytes(&bytes).unwrap();
            confirmed += usize::from(message.misc().video_received());
            assert!(!message.has_video_frame_receipt());
        }
        assert_eq!(confirmed, if is_shown { 3 } else { 0 });
    }
}

/// The host lets no more pictures wait for a slow decoder than it takes in a round trip, so it has to know what waits.
#[tokio::test(flavor = "current_thread")]
async fn the_host_learns_which_pictures_wait_for_the_decoder() {
    use crate::viewer_pipeline_smoke_tests::ViewerPipelineUi;

    let (mut viewer, mut host) = keyed_pair().await;
    let mut handler = Session::<ViewerPipelineUi>::default();
    handler.ui_handler = ViewerPipelineUi::with_display_count(16);
    handler.lc.write().unwrap().conn_type = ConnType::DEFAULT_CONN;
    let (sender, receiver) = client::viewer_command_channel();
    let (_, refresh) = viewer_video_refresh_channel();
    let mut remote = Remote::new(handler, receiver, sender, refresh);
    let now = std::time::Instant::now();
    let login = login(1).write_to_bytes().unwrap();
    assert!(remote.handle_msg_from_peer(&login, now, &mut viewer, None).await);
    // This decoder takes a picture whenever the test says so.
    assert!(remote.new_video_thread(1, &mut viewer).await);
    let (video_sender, pictures) = client::video_mailbox();
    video_sender.tell_progress_to(remote.decoder_progress.clone());
    let (take, may_take) = std::sync::mpsc::channel::<()>();
    let decoder = std::thread::spawn(move || {
        while may_take.recv().is_ok() && pictures.recv().is_some() {}
    });
    remote.video_threads.get_mut(&1).unwrap().media_thread = OwnedVideoThread::new("test", video_sender, decoder);

    let (picture, _) = client::video_handler_tests::visible_and_hidden_frames();
    let frame = |display, generation| {
        let mut message = Message::new();
        message.set_video_frame(VideoFrame { display, generation, ..picture.clone() });
        message.write_to_bytes().unwrap()
    };
    async fn told(host: &mut Stream) -> Vec<(i32, u64, u64)> {
        let mut told = Vec::new();
        while let Ok(Some(Ok(bytes))) = time::timeout(Duration::from_millis(200), host.next()).await {
            let message = Message::parse_from_bytes(&bytes).unwrap();
            if message.has_video_frame_receipt() {
                let receipt = message.video_frame_receipt();
                told.push((receipt.display, receipt.generation, receipt.taken));
            }
        }
        told
    }
    // Each is a key frame, so the next one replaces it, and the decoder has done with it.
    for (generation, expected) in [(3, vec![(1, 3, 2)]), (4, vec![(1, 4, 2), (1, 0, 3)])] {
        assert!(remote.handle_msg_from_peer(&frame(1, generation), now, &mut viewer, None).await);
        assert_eq!(told(&mut host).await, expected);
    }
    // The decoder takes the last one, and waits for the next.
    take.send(()).unwrap();
    take.send(()).unwrap();
    let mut news = Vec::new();
    while news.is_empty() {
        remote.decoder_progress.notified().await;
        assert!(remote.tell_what_decoders_took(&mut viewer).await);
        news = told(&mut host).await;
    }
    assert_eq!(news, [(1, 0, 4)]);
    assert!(remote.handle_msg_from_peer(&frame(1, 5), now, &mut viewer, None).await);
    assert_eq!(told(&mut host).await, [(1, 5, 5)], "one message is enough");
    // Nobody looks at this display.
    assert!(remote.handle_msg_from_peer(&frame(2, 9), now, &mut viewer, None).await);
    assert_eq!(told(&mut host).await, [(2, 9, 9)]);
    drop(take);
}

#[tokio::test(flavor = "current_thread")]
async fn only_the_displays_that_the_viewer_wants_get_a_decoder() {
    use crate::viewer_pipeline_smoke_tests::ViewerPipelineUi;

    let (mut viewer, _host) = keyed_pair().await;
    let mut handler = Session::<ViewerPipelineUi>::default();
    handler.ui_handler = ViewerPipelineUi::with_display_count(16);
    {
        let mut lc = handler.lc.write().unwrap();
        lc.id = "127.0.0.1".to_owned();
        lc.conn_type = ConnType::DEFAULT_CONN;
    }
    let (sender, receiver) = client::viewer_command_channel();
    let (_, refresh) = viewer_video_refresh_channel();
    let mut remote = Remote::new(handler, receiver, sender, refresh);

    let (picture, _) = client::video_handler_tests::visible_and_hidden_frames();
    let mut generation = 0;
    let mut pictures = || -> Vec<Message> {
        generation += 1;
        let of = |display| {
            let mut frame = picture.clone();
            frame.display = display;
            frame.generation = generation;
            let mut message = Message::new();
            message.set_video_frame(frame);
            message
        };
        (0..16).map(of).collect()
    };

    let mut arrive = vec![login(1)];
    arrive.extend(pictures());
    // The host may not add displays by logging the viewer in once more.
    arrive.push(login(2));
    arrive.extend(pictures());
    let select = client::DisplaySelectionCommand::capture_set(vec![0, 3]).unwrap();
    for (messages, selection, expected) in [
        (arrive, Some(select), vec![1]),
        (pictures(), None, vec![0, 1, 3]),
    ] {
        for message in messages {
            let bytes = message.write_to_bytes().unwrap();
            let now = std::time::Instant::now();
            assert!(remote.handle_msg_from_peer(&bytes, now, &mut viewer, None).await);
        }
        let mut decoders: Vec<_> = remote.video_threads.keys().copied().collect();
        decoders.sort_unstable();
        assert_eq!(decoders, expected);
        if let Some(selection) = selection {
            let selection = Data::DisplaySelection(selection);
            assert!(remote.handle_msg_from_ui(selection, &mut viewer).await);
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_computer_without_a_screen_is_told_from_a_fault() {
    let mut nothing = login(0);
    let info = nothing.mut_login_response().mut_peer_info();
    info.displays.clear();
    info.features.mut_or_insert_default().terminal = true;
    let bytes = nothing.write_to_bytes().unwrap();
    for (conn_type, reason) in [
        (ConnType::DEFAULT_CONN, Some(client::NO_SCREEN)),
        (ConnType::VIEW_CAMERA, Some("No cameras")),
        (ConnType::TERMINAL, None),
        (ConnType::FILE_TRANSFER, None),
    ] {
        let (mut viewer, _host) = keyed_pair().await;
        let mut remote = remote(conn_type);
        let goes_on = remote.handle_msg_from_peer(&bytes, std::time::Instant::now(), &mut viewer, None).await;
        assert_eq!(goes_on, reason.is_none(), "{conn_type:?}");
        // With this title the box offers to connect again.
        let told: Vec<_> = reason.iter().map(|reason| format!("error: Connection Error: {reason}")).collect();
        let mut errors = remote.handler.ui_handler.take_errors();
        // This interface is made for pictures and complains about the other sessions.
        errors.retain(|error| error.starts_with("error: "));
        assert_eq!(errors, told);
    }
}

/// A host up to hardened.6 names the display that was the main one when its server process began, and begins to capture
/// it. When it is gone, the viewer has to ask for another one, or every attempt to control that computer ends the same.
#[tokio::test(flavor = "current_thread")]
async fn a_host_that_begins_with_a_display_that_is_gone_is_asked_for_the_first_one() {
    for (named, is_gone) in [(15, false), (16, true), (-1, true)] {
        let (mut viewer, mut host) = keyed_pair().await;
        let mut remote = remote(ConnType::DEFAULT_CONN);
        let sent = exchange(&mut remote, &mut viewer, &mut host, &login(named)).await;
        assert!(remote.handler.ui_handler.take_errors().is_empty());
        assert_eq!(remote.wanted_displays, HashSet::from([if is_gone { 0 } else { 15 }]));
        let asked: Vec<_> = sent
            .iter()
            .filter_map(|message| match message.misc().union.as_ref()? {
                misc::Union::SwitchDisplay(switch) => Some(("switch", vec![switch.display, switch.width])),
                misc::Union::CaptureDisplays(capture) => Some(("capture", capture.set.clone())),
                misc::Union::RefreshVideoDisplay(display) => Some(("refresh", vec![*display])),
                _ => None,
            })
            .collect();
        let expected = [("switch", vec![0, 0]), ("capture", vec![0]), ("refresh", vec![0])];
        assert_eq!(asked, if is_gone { &expected[..] } else { &[] });
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_display_without_memory_is_asked_for_again_when_there_is_enough() {
    let (mut viewer, _host) = keyed_pair().await;
    let mut remote = remote(ConnType::DEFAULT_CONN);
    let (requests, requested) = viewer_video_refresh_channel();
    *remote.handler.video_refresh_sender.write().unwrap() = Some(requests);
    remote.handler.lc.write().unwrap().peer_info =
        Some(PeerInfo { displays: vec![DisplayInfo::default()], ..Default::default() });
    // Its decoder gets no picture, so only this test changes what it waits for.
    assert!(remote.new_video_thread(0, &mut viewer).await);
    let begun = std::time::Instant::now();
    // More than there is, and then others give memory back. The one byte is always there. A try that fails makes the next pause longer.
    for (seconds, needs, asks) in [
        (0, 0, false),
        (1, usize::MAX, false),
        (2, 1, true),
        (3, 1, false),
        (4, 1, true),
        (7, 1, false),
        (8, 1, true),
        (15, 1, false),
        (16, 1, true),
        (18, 0, false),
        (19, 1, true),
    ] {
        remote.video_threads[&0].picture.needs.store(needs, Ordering::Relaxed);
        remote.show_what_fits_again(begun + Duration::from_secs(seconds));
        // Without the feature `flutter`, a request is always one for all displays.
        let display = if cfg!(feature = "flutter") {
            ViewerVideoRefreshRequest::KeyFrame(0)
        } else {
            ViewerVideoRefreshRequest::All
        };
        assert_eq!(requested.try_recv(), asks.then_some(display), "after {seconds} s");
    }

    // The pause has grown. If other pictures give something back meanwhile, the next try does not wait for its end.
    let mut others = scrap::picture_memory::Held::default();
    others.resize(5 << 20).unwrap();
    let again = begun + Duration::from_secs(1_000);
    remote.show_what_fits_again(again);
    while requested.try_recv().is_some() {}
    remote.show_what_fits_again(again + Duration::from_secs(1));
    assert_eq!(requested.try_recv(), None);
    drop(others);
    remote.show_what_fits_again(again + Duration::from_secs(2));
    assert!(requested.try_recv().is_some());

    // The new try is no picture yet. If this fails as well, the pause before the next one has to be longer.
    let picture = remote.video_threads[&0].picture.clone();
    remote.want_displays(&[0]);
    assert!(remote.handle_video_refresh(ViewerVideoRefreshRequest::Display(0), &mut viewer).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(picture.needs.load(Ordering::Relaxed), 1);
    // A display that nobody watches needs nothing.
    remote.want_displays(&[]);
    for _ in 0..100 {
        if picture.needs.load(Ordering::Relaxed) == 0 { return; }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the decoder thread did not let go of the display");
}

/// The host begins its capture anew for the user, and for a decoder only if it is too old to know better.
#[tokio::test(flavor = "current_thread")]
async fn a_decoder_asks_for_a_key_frame_and_the_user_for_a_new_capture() {
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = remote(ConnType::DEFAULT_CONN);
    let (requests, requested) = viewer_video_refresh_channel();
    for (request, receipts, is_anew) in [
        (ViewerVideoRefreshRequest::KeyFrame(1), Some(VideoReceipts::Exact), false),
        (ViewerVideoRefreshRequest::KeyFrame(1), Some(VideoReceipts::Plain), true),
        (ViewerVideoRefreshRequest::Display(1), Some(VideoReceipts::Exact), true),
    ] {
        requests.request(request).unwrap();
        remote.video_receipts = receipts;
        assert!(remote.handle_video_refresh(requested.try_recv().unwrap(), &mut viewer).await);
        let sent = Message::parse_from_bytes(&host.next().await.unwrap().unwrap()).unwrap();
        let expected = if is_anew { misc::Union::RefreshVideoDisplay(1) } else { misc::Union::NeedsKeyFrame(1) };
        assert_eq!(sent.misc().union, Some(expected));
    }
    // Both at once are one new capture.
    use ViewerVideoRefreshRequest::{All, Display, KeyFrame};
    for (asked, sent) in [
        (vec![KeyFrame(1), Display(1), KeyFrame(1)], vec![Display(1)]),
        (vec![KeyFrame(1), KeyFrame(0), KeyFrame(1), Display(2)], vec![Display(2), KeyFrame(1), KeyFrame(0)]),
        (vec![KeyFrame(1), Display(2), All, KeyFrame(0)], vec![All]),
    ] {
        for request in asked { requests.request(request).unwrap(); }
        assert_eq!(std::iter::from_fn(|| requested.try_recv()).collect::<Vec<_>>(), sent);
    }
}

fn capture(displays: CaptureDisplays) -> Message {
    let mut misc = Misc::new();
    misc.set_capture_displays(displays);
    let mut message = Message::new();
    message.set_misc(misc);
    message
}

/// The host shall send these displays.
fn shows(displays: &[i32]) -> Message { capture(CaptureDisplays { set: displays.to_vec(), ..Default::default() }) }

/// The host shall send these displays no more.
fn rests(displays: &[i32]) -> Message { capture(CaptureDisplays { sub: displays.to_vec(), ..Default::default() }) }

/// What the viewer has sent about its displays and with the mouse.
async fn sent_for_pictures(remote: &mut TestRemote, viewer: &mut Stream, host: &mut Stream, message: &Message) -> Vec<Message> {
    let sent = exchange(remote, viewer, host, message).await;
    let is_relevant = |message: &Message| match &message.union {
        Some(message::Union::MouseEvent(_)) => true,
        Some(message::Union::Misc(misc)) => matches!(misc.union, Some(misc::Union::CaptureDisplays(_) | misc::Union::SwitchDisplay(_))),
        _ => false,
    };
    sent.into_iter().filter(is_relevant).collect()
}

/// The app of a phone is in the background. Neither the decoder nor the network has anything to do then.
#[tokio::test(flavor = "current_thread")]
async fn displays_that_nobody_sees_rest_until_somebody_does() {
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = remote(ConnType::DEFAULT_CONN);
    remote.recording_requested = false;
    remote.peer_info.display_count = 3;
    remote.peer_info.announced_displays = 3;
    let session = remote.handler.clone();
    let nothing = Message::new();
    remote.want_displays(&[2, 0]);
    // The system says several times that the app is hidden, and also that it is there when it had not been away.
    for (seen, wanted) in [(true, 2), (false, 0), (false, 0), (true, 2), (true, 2)] {
        session.pictures_unseen.store(!seen, Ordering::Release);
        assert!(remote.handle_msg_from_ui(Data::PicturesSeen, &mut viewer).await);
        assert_eq!(remote.wanted_displays.len(), wanted);
    }
    assert_eq!(sent_for_pictures(&mut remote, &mut viewer, &mut host, &nothing).await, [rests(&[0, 2]), shows(&[0, 2])]);

    // Another choice meanwhile is shown later, and not at once. The host begins with a display that it is switched to.
    session.pictures_unseen.store(true, Ordering::Release);
    assert!(remote.handle_msg_from_ui(Data::PicturesSeen, &mut viewer).await);
    let switch = client::DisplaySelectionSwitch::new(1, 0, 0);
    let select = client::DisplaySelectionCommand::selection(Some(switch), vec![1], client::DisplaySelectionRefresh::All).unwrap();
    assert!(remote.handle_msg_from_ui(Data::DisplaySelection(select), &mut viewer).await);
    assert!(remote.wanted_displays.is_empty());
    let sent = sent_for_pictures(&mut remote, &mut viewer, &mut host, &nothing).await;
    assert_eq!((sent.len(), &sent[0], &sent[2]), (3, &rests(&[0, 2]), &rests(&[1])));
    session.pictures_unseen.store(false, Ordering::Release);
    assert!(remote.handle_msg_from_ui(Data::PicturesSeen, &mut viewer).await);
    assert_eq!(remote.wanted_displays, HashSet::from([1]));
    assert_eq!(sent_for_pictures(&mut remote, &mut viewer, &mut host, &nothing).await, [shows(&[1])]);

    // Whoever records wants all of it, and when he has stopped, the pictures rest as well.
    remote.recording_requested = true;
    session.pictures_unseen.store(true, Ordering::Release);
    assert!(remote.handle_msg_from_ui(Data::PicturesSeen, &mut viewer).await);
    assert_eq!(remote.wanted_displays, HashSet::from([1]));
    assert!(remote.handle_msg_from_ui(Data::RecordScreen(false), &mut viewer).await);
    assert!(remote.wanted_displays.is_empty());
    assert_eq!(sent_for_pictures(&mut remote, &mut viewer, &mut host, &nothing).await, [rests(&[1])]);
}

/// A phone in the background often loses its connection. The next one must not send pictures that nobody sees.
#[tokio::test(flavor = "current_thread")]
async fn a_new_connection_in_the_background_begins_without_pictures() {
    use crate::viewer_pipeline_smoke_tests::ViewerPipelineUi;

    let mut session = Session::<ViewerPipelineUi>::default();
    session.ui_handler = ViewerPipelineUi::with_display_count(16);
    {
        let mut lc = session.lc.write().unwrap();
        lc.id = "127.0.0.1".to_owned();
        lc.conn_type = ConnType::DEFAULT_CONN;
    }
    let connects = || {
        let (sender, receiver) = client::viewer_command_channel();
        let (_, refresh) = viewer_video_refresh_channel();
        let mut remote = Remote::new(session.clone(), receiver, sender, refresh);
        remote.recording_requested = false;
        remote
    };
    let (picture, _) = client::video_handler_tests::visible_and_hidden_frames();
    let picture_of = |display, generation| {
        let mut message = Message::new();
        message.set_video_frame(VideoFrame { display, generation, ..picture.clone() });
        message
    };

    // The connection is lost while the app is in the background, and there is none when the system says so.
    session.pictures_unseen.store(true, Ordering::Release);
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = connects();
    // Nothing is known of any display yet.
    assert!(remote.handle_msg_from_ui(Data::PicturesSeen, &mut viewer).await);
    assert_eq!(sent_for_pictures(&mut remote, &mut viewer, &mut host, &login(2)).await, [rests(&[2])]);
    // One was on its way already. It is confirmed, and nothing decodes it.
    assert!(sent_for_pictures(&mut remote, &mut viewer, &mut host, &picture_of(2, 1)).await.is_empty());
    assert!(remote.video_threads.is_empty() && remote.wanted_displays.is_empty());
    // What else waits for the first picture, such as the privacy mode, does not wait for this.
    assert!(remote.first_frame);
    // The window misses its first picture and wants to wake the screen there with a click.
    assert!(remote.handle_msg_from_ui(Data::WakingClick, &mut viewer).await);
    assert!(tokio::time::timeout(Duration::from_millis(400), remote.receiver.recv()).await.is_err());
    // Then it asks for what it showed before the connection was lost.
    let select = client::DisplaySelectionCommand::capture_set(vec![0, 3]).unwrap();
    assert!(remote.handle_msg_from_ui(Data::DisplaySelection(select), &mut viewer).await);
    assert_eq!(sent_for_pictures(&mut remote, &mut viewer, &mut host, &Message::new()).await, [rests(&[0, 3])]);

    // The owner comes back, and the pictures with him.
    session.pictures_unseen.store(false, Ordering::Release);
    assert!(remote.handle_msg_from_ui(Data::PicturesSeen, &mut viewer).await);
    assert_eq!(sent_for_pictures(&mut remote, &mut viewer, &mut host, &Message::new()).await, [shows(&[0, 3])]);
    for display in [0, 3] {
        exchange(&mut remote, &mut viewer, &mut host, &picture_of(display, 2)).await;
    }
    assert_eq!(remote.video_threads.len(), 2);

    // The host has restarted meanwhile, and one of two displays is gone. It would end a session that asks for that one.
    session.pictures_unseen.store(true, Ordering::Release);
    assert!(remote.handle_msg_from_ui(Data::PicturesSeen, &mut viewer).await);
    (remote.peer_info.display_count, remote.peer_info.announced_displays) = (1, 1);
    session.pictures_unseen.store(false, Ordering::Release);
    assert!(remote.handle_msg_from_ui(Data::PicturesSeen, &mut viewer).await);
    assert_eq!(sent_for_pictures(&mut remote, &mut viewer, &mut host, &Message::new()).await, [rests(&[0, 3]), shows(&[0])]);

    // A connection with the app in front begins as ever.
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = connects();
    assert!(sent_for_pictures(&mut remote, &mut viewer, &mut host, &login(1)).await.is_empty());
    assert_eq!(remote.wanted_displays, HashSet::from([1]));
    assert!(!remote.first_frame);
}

/// An old picture that stands still looks alive.
#[tokio::test(flavor = "current_thread")]
async fn a_display_without_a_new_picture_says_so_until_it_has_one() {
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = remote(ConnType::DEFAULT_CONN);
    let (requests, mut requested) = viewer_video_refresh_channel();
    *remote.handler.video_refresh_sender.write().unwrap() = Some(requests);
    let displays = PeerInfo { displays: vec![DisplayInfo { width: 64, height: 64, ..Default::default() }; 2], ..Default::default() };
    remote.peer_info.display_count = 2;
    remote.peer_info.announced_displays = 2;
    remote.handler.lc.write().unwrap().peer_info = Some(displays);
    let notes = remote.handler.ui_handler.picture_notes.clone();
    let noted = || notes.lock().unwrap().clone().into_iter().map(|(display, note)| (display, note.chars().take(20).collect::<String>())).collect::<Vec<_>>();
    let shows = |remote: &TestRemote, display: usize| {
        let picture = &remote.video_threads[&display].picture;
        picture.is_fresh.store(true, Ordering::Relaxed);
        *picture.last_shown.lock().unwrap() = Some(std::time::Instant::now());
    };
    let general = || "There is no new pict".to_owned();
    let begun = std::time::Instant::now();
    let after = |seconds: u64| begun + Duration::from_secs(seconds);
    remote.want_displays(&[0, 1]);
    // Until the first picture of the session the window waits with a dialog.
    remote.tell_missing_pictures(after(0));
    remote.tell_missing_pictures(after(10));
    assert!(noted().is_empty());

    // Display 0 has a picture. The other one never gets a decoder, because the host sends nothing.
    assert!(remote.new_video_thread(0, &mut viewer).await);
    remote.video_threads[&0].media_thread.admit_received_frame(VideoFrame::default(), true, begun);
    tokio::time::sleep(Duration::from_millis(200)).await;
    shows(&remote, 0);
    while requested.try_recv().is_some() {}
    remote.tell_missing_pictures(after(11));
    assert_eq!(noted(), [(1, general())]);
    // The request for it can be lost, and then a screen that rests would stay covered. So it is asked for again.
    let mut asked = Vec::new();
    for second in 11..200 {
        remote.tell_missing_pictures(after(second));
        while let Some(request) = requested.try_recv() {
            asked.push((second, request));
        }
    }
    // Two questions without an answer: once the host has to begin its capture anew, whatever it thinks of it.
    use ViewerVideoRefreshRequest::{Display, KeyFrame};
    let expected = [(11, KeyFrame(1)), (16, KeyFrame(1)), (26, Display(1)), (46, KeyFrame(1)), (86, KeyFrame(1)), (146, KeyFrame(1))];
    assert_eq!(asked, expected);

    // The host says why, also for a display whose last picture was fine. That is a line on it and no dialog.
    let says = |display: u32, text: &str| {
        let mut message = Message::new();
        message.set_message_box(MessageBox {
            msgtype: "custom-nook-nocancel-hasclose".into(), title: "No picture".into(), text: text.into(), display, ..Default::default()
        });
        message
    };
    exchange(&mut remote, &mut viewer, &mut host, &says(2, "There is not enough memory")).await;
    exchange(&mut remote, &mut viewer, &mut host, &says(1, "The screen cannot be read")).await;
    assert_eq!(noted(), [(0, "The screen cannot be".to_owned()), (1, "There is not enough ".to_owned())]);
    assert_eq!(remote.handler.ui_handler.message_boxes(), 0);
    // One that came before the message and took long to decode says nothing against it.
    *remote.video_threads[&0].picture.last_shown.lock().unwrap() = Some(begun);
    remote.tell_missing_pictures(after(12));
    assert_eq!(noted().len(), 2);
    // A new picture is the better answer.
    shows(&remote, 0);
    remote.tell_missing_pictures(after(12));
    assert_eq!(noted(), [(1, "There is not enough ".to_owned())]);

    // This computer has no memory for it, and later it has.
    *remote.video_threads[&0].picture.reason.lock().unwrap() = Some("Not enough of it here".to_owned());
    remote.tell_missing_pictures(after(13));
    assert_eq!(noted()[0], (0, "Not enough of it her".to_owned()));
    *remote.video_threads[&0].picture.reason.lock().unwrap() = None;
    remote.tell_missing_pictures(after(14));
    assert_eq!(noted().len(), 1);
    // Nobody watches the other one any more. And a screen that rests for an hour is no old picture.
    remote.want_displays(&[0]);
    remote.tell_missing_pictures(after(3_600));
    assert!(noted().is_empty());

    // An older host, or a message about all displays.
    exchange(&mut remote, &mut viewer, &mut host, &says(0, "No format that this")).await;
    assert_eq!(noted().len(), 1);
    // A display that does not exist gets nothing.
    shows(&remote, 0);
    remote.tell_missing_pictures(after(3_601));
    exchange(&mut remote, &mut viewer, &mut host, &says(u32::MAX, "x")).await;
    assert!(remote.no_picture_because.keys().all(|display| matches!(display, None | Some(0 | 1))));
}

#[tokio::test(flavor = "current_thread")]
async fn a_listing_with_an_escaping_name_ends_its_download() {
    let fixture = Fixture::new();
    let (mut viewer, mut host) = keyed_pair().await;
    for names in [
        &["/etc/passwd"][..],
        &["../outside"],
        &["ok", "nested/../../outside"],
        &["ok", ""],
        // The checks on the receive job alone accept each of these.
        &["./file"],
        &["nested/./file"],
        &["nested//file"],
        &["nested/"],
        &["ok", "nested/."],
    ] {
        let mut remote = remote(ConnType::FILE_TRANSFER);
        remote.write_jobs.push(fs::TransferJob::new_write(
            371,
            fs::JobType::Generic,
            "/srv".to_owned(),
            fixture.0.join("item"),
            0,
            false,
            true,
            true,
        ));
        let sent = exchange(&mut remote, &mut viewer, &mut host, &listing(371, names)).await;
        assert!(remote.write_jobs.is_empty(), "{names:?}");
        assert!(
            matches!(
                sent.as_slice(),
                [Message {
                    union: Some(message::Union::FileAction(FileAction {
                        union: Some(file_action::Union::Cancel(FileTransferCancel {
                            id: 371,
                            ..
                        })),
                        ..
                    })),
                    ..
                }]
            ),
            "{names:?}: {sent:?}"
        );
        assert_eq!(std::fs::read_dir(&fixture.0).unwrap().count(), 0);
    }

    let mut remote = remote(ConnType::FILE_TRANSFER);
    remote.write_jobs.push(fs::TransferJob::new_write(
        371,
        fs::JobType::Generic,
        "/srv".to_owned(),
        fixture.0.join("item"),
        0,
        false,
        true,
        true,
    ));
    let names = ["a:b", "back\\slash", "nested/new\nline", "aux", "ends."];
    let sent = exchange(&mut remote, &mut viewer, &mut host, &listing(371, &names)).await;
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(remote.write_jobs[0].files().len(), names.len());
}

#[tokio::test(flavor = "current_thread")]
async fn a_request_for_too_much_of_a_file_has_an_answer() {
    let (mut viewer, mut host) = keyed_pair().await;
    let request = |cb_requested| clip(clipboard::ClipboardFile::FileContentsRequest {
        stream_id: 5, list_index: 0, dw_flags: 2, n_position_low: 0, n_position_high: 0, cb_requested,
        have_clip_data_id: false, clip_data_id: 0,
    });
    let refused = clip(clipboard::ClipboardFile::FileContentsResponse {
        msg_flags: clipboard::RESPONSE_FAIL, stream_id: 5, requested_data: vec![] });
    for (conn_type, answers) in [(ConnType::DEFAULT_CONN, vec![refused]), (ConnType::FILE_TRANSFER, vec![])] {
        let mut remote = remote(conn_type);
        let sent = exchange(&mut remote, &mut viewer, &mut host, &request(100_000_000)).await;
        assert_eq!(sent, answers, "{conn_type:?}");
    }
}

fn ahead(id: i32, files: &[i32], overwrite: Option<bool>) -> Message {
    let mut message = Message::new();
    message.mut_file_response().set_ahead(FileTransferAhead {
        id,
        files: files.iter().map(|file_num| AheadFile { file_num: *file_num, size: 1, ..Default::default() }).collect(),
        overwrite,
        resumes: true,
        ..Default::default()
    });
    message
}

fn bundle(id: i32, files: &[i32]) -> Message {
    let mut message = Message::new();
    message.mut_file_response().set_bundle(FileTransferBundle {
        id,
        files: files.to_vec(),
        sizes: vec![1; files.len()],
        data: vec![b'x'; files.len()].into(),
        ..Default::default()
    });
    message
}

/// What a host says about files before their turn decides nothing here, and concerns only its own job.
#[tokio::test(flavor = "current_thread")]
async fn a_host_cannot_abuse_files_that_it_announces() {
    let fixture = Fixture::new();
    std::fs::write(fixture.0.join("b"), "mine").unwrap();
    let (mut viewer, mut host) = keyed_pair().await;
    let download = |id| {
        let mut job = fs::TransferJob::new_write(id, fs::JobType::Generic, "/srv".to_owned(), fixture.0.clone(), 0, false,
            true, true);
        job.conn_id = -1;
        job
    };
    let mut list = listing(371, &["a", "b", "c"]);
    list.mut_file_response().mut_dir().piece = Some(FileListPiece::default()).into();
    let is_cancel = |sent: &[Message], id| matches!(sent, [message]
        if matches!(&message.file_action().union, Some(file_action::Union::Cancel(cancel)) if cancel.id == id));

    let mut remote = remote(ConnType::FILE_TRANSFER);
    remote.write_jobs.push(download(371));
    exchange(&mut remote, &mut viewer, &mut host, &list).await;
    // Nobody asked for job 9.
    for message in [ahead(9, &[0], None), bundle(9, &[0])] {
        assert!(exchange(&mut remote, &mut viewer, &mut host, &message).await.is_empty());
    }
    // The host claims that the user replaces everything, and that this is another attempt.
    let sent = exchange(&mut remote, &mut viewer, &mut host, &ahead(371, &[0, 1], Some(true))).await;
    let [answer] = sent.as_slice() else { panic!("{sent:?}") };
    let answers = answer.file_action().ahead_answers();
    assert_eq!((answers.files.as_slice(), answers.answers.iter().map(|answer| answer.value()).collect::<Vec<_>>()),
        (&[0, 1][..], vec![file_ahead_answers::Answer::Send as i32, file_ahead_answers::Answer::AtItsTurn as i32]));
    // It sends the other one nevertheless.
    let sent = exchange(&mut remote, &mut viewer, &mut host, &bundle(371, &[0, 1])).await;
    assert!(is_cancel(&sent, 371) && remote.write_jobs.is_empty(), "{sent:?}");
    assert_eq!(std::fs::read(fixture.0.join("b")).unwrap(), b"mine");
    assert!(!fixture.0.join("a").exists());
    // The job is over, and what still comes for it changes nothing.
    for message in [bundle(371, &[2]), ahead(371, &[2], None)] {
        assert!(exchange(&mut remote, &mut viewer, &mut host, &message).await.is_empty());
    }

    // Answers for files that nobody announced end that upload, and not the other one.
    for id in [5, 6] {
        use hbb_common::path_style::PathStyle::Unix;
        let pieces = fs::Pieces { styles: (Unix, Unix), start_at: String::new() };
        let mut job = fs::TransferJob::new_read_in_pieces(id, fs::JobType::Generic, "/srv".to_owned(), fixture.0.clone(), 0,
            true, false, true, pieces).unwrap();
        job.announce_ahead();
        remote.read_jobs.push(job);
    }
    let mut message = Message::new();
    message.mut_file_action().set_ahead_answers(FileAheadAnswers { id: 5, files: vec![0], answers: vec![
        file_ahead_answers::Answer::Send.into()], ..Default::default() });
    let sent = exchange(&mut remote, &mut viewer, &mut host, &message).await;
    assert!(is_cancel(&sent, 5), "{sent:?}");
    assert_eq!(remote.read_jobs.iter().map(|job| job.id()).collect::<Vec<_>>(), [6]);
    remote.read_jobs.clear();
}

fn asks(action: file_action::Union) -> Data {
    let mut message = Message::new();
    message.set_file_action(FileAction { union: Some(action), ..Default::default() });
    Data::FileMessage(message)
}

#[tokio::test(flavor = "current_thread")]
async fn a_host_lists_only_the_folders_that_were_asked_for() {
    let (mut viewer, mut host) = keyed_pair().await;
    let mut empty_dirs = Message::new();
    empty_dirs.mut_file_response().set_empty_dirs(ReadEmptyDirsResponse {
        path: "/srv".to_owned(),
        empty_dirs: vec![FileDirectory { path: "/srv/a".to_owned(), ..Default::default() }],
        ..Default::default()
    });
    for conn_type in [ConnType::DEFAULT_CONN, ConnType::VIEW_CAMERA, ConnType::TERMINAL, ConnType::PORT_FORWARD] {
        let mut remote = remote(conn_type);
        for message in [&listing(0, &["a"]), &listing(371, &["a"]), &empty_dirs] {
            exchange(&mut remote, &mut viewer, &mut host, message).await;
        }
        assert!(remote.handler.ui_handler.take_file_lists().is_empty(), "{conn_type:?}");
        assert_eq!(remote.handler.ui_handler.empty_folder_lists(), 0, "{conn_type:?}");
    }

    let mut remote = remote(ConnType::FILE_TRANSFER);
    let ui = remote.handler.ui_handler.clone();
    // The home folder comes without a question, but once.
    for _ in 0..2 {
        exchange(&mut remote, &mut viewer, &mut host, &listing(0, &["home"])).await;
    }
    exchange(&mut remote, &mut viewer, &mut host, &listing(9, &["a"])).await;
    exchange(&mut remote, &mut viewer, &mut host, &empty_dirs).await;
    assert_eq!(ui.take_file_lists(), [(0, 1)]);
    assert_eq!(ui.empty_folder_lists(), 0);

    // Each question has its answer, also if several wait.
    for path in ["/srv", "/srv/a"] {
        let question = ReadDir { path: path.to_owned(), ..Default::default() };
        assert!(remote.handle_msg_from_ui(asks(file_action::Union::ReadDir(question)), &mut viewer).await);
    }
    let question = ReadEmptyDirs { path: "/srv".to_owned(), ..Default::default() };
    assert!(remote.handle_msg_from_ui(asks(file_action::Union::ReadEmptyDirs(question)), &mut viewer).await);
    let question = Data::RemoveDirAll((9, "/srv/a".to_owned(), true, true));
    assert!(remote.handle_msg_from_ui(question, &mut viewer).await);
    for _ in 0..3 {
        exchange(&mut remote, &mut viewer, &mut host, &listing(0, &["a", "b"])).await;
        exchange(&mut remote, &mut viewer, &mut host, &listing(9, &["a", "b", "c"])).await;
        exchange(&mut remote, &mut viewer, &mut host, &empty_dirs).await;
    }
    assert_eq!(ui.take_file_lists(), [(0, 2), (9, 3), (0, 2)]);
    assert_eq!(ui.empty_folder_lists(), 1);

    // Two bytes are enough for a file without a name, and the window would need a thousand for it.
    let question = ReadDir { path: "/srv".to_owned(), ..Default::default() };
    assert!(remote.handle_msg_from_ui(asks(file_action::Union::ReadDir(question)), &mut viewer).await);
    exchange(&mut remote, &mut viewer, &mut host, &listing(0, &["a", ""])).await;
    assert!(ui.take_file_lists().is_empty());
    assert_eq!(ui.take_folder_errors().len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn a_list_that_would_fill_the_memory_is_not_shown() {
    let (mut viewer, mut host) = keyed_pair().await;
    for (files, shown, errors) in [(MAX_SHOWN_FILES, vec![(0, MAX_SHOWN_FILES)], 0), (MAX_SHOWN_FILES + 1, vec![], 1)] {
        // The home folder, which comes without a question.
        let mut remote = remote(ConnType::FILE_TRANSFER);
        exchange(&mut remote, &mut viewer, &mut host, &listing(0, &vec!["a"; files])).await;
        assert_eq!(remote.handler.ui_handler.take_file_lists(), shown);
        assert_eq!(remote.handler.ui_handler.take_folder_errors().len(), errors);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_changed_display_has_no_more_than_a_first_one() {
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = remote(ConnType::DEFAULT_CONN);
    let resolution = |width, height| Resolution { width, height, ..Default::default() };
    let mut resolutions = vec![resolution(0, 0), resolution(-1, 700), resolution(1920, 1080)];
    resolutions.resize(1_000_000, resolution(800, 600));
    let mut message = Message::new();
    message.mut_misc().set_switch_display(SwitchDisplay {
        x: i32::MIN,
        width: i32::MAX,
        height: -1,
        resolutions: Some(SupportedResolutions { resolutions, ..Default::default() }).into(),
        original_resolution: Some(resolution(i32::MAX, 5)).into(),
        ..Default::default()
    });
    exchange(&mut remote, &mut viewer, &mut host, &message).await;
    let shown = remote.handler.ui_handler.switched_display().unwrap();
    assert_eq!((shown.x, shown.width, shown.height),
        (-MAX_PEER_DISPLAY_ORIGIN_ABS, MAX_PEER_DISPLAY_DIMENSION, 0));
    assert!(shown.original_resolution.is_none());
    assert_eq!(shown.resolutions.resolutions.len(), MAX_PEER_INFO_RESOLUTIONS - 2);
    assert_eq!(shown.resolutions.resolutions[0], resolution(1920, 1080));

    let mut message = Message::new();
    let honest = SwitchDisplay {
        display: 0,
        x: -1920,
        y: 40,
        width: 1920,
        height: 1080,
        resolutions: Some(SupportedResolutions {
            resolutions: vec![resolution(1920, 1080), resolution(1280, 720)], ..Default::default() }).into(),
        original_resolution: Some(resolution(0, 0)).into(),
        ..Default::default()
    };
    message.mut_misc().set_switch_display(honest.clone());
    exchange(&mut remote, &mut viewer, &mut host, &message).await;
    assert_eq!(remote.handler.ui_handler.switched_display(), Some(honest));
}

#[tokio::test(flavor = "current_thread")]
async fn a_host_cannot_fill_the_memory_with_errors_and_names() {
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = remote(ConnType::FILE_TRANSFER);
    let ui = remote.handler.ui_handler.clone();
    let long = "x".repeat(1024 * 1024);
    for folder in [None, Some("/srv".to_owned())] {
        let mut message = Message::new();
        message.mut_file_response().set_error(FileTransferError {
            id: 5, error: long.clone(), folder, ..Default::default() });
        exchange(&mut remote, &mut viewer, &mut host, &message).await;
    }
    let shown = [ui.take_errors(), ui.take_folder_errors()].concat();
    assert_eq!(shown.len(), 2);
    assert!(shown.iter().all(|error| error.len() < 2 * crate::peer_text::MAX_PEER_UI_TEXT_BYTES));

    let changed = |id| {
        let mut message = fs::new_file_error(id, "", -1);
        message.mut_file_response().mut_error().changed_names = Some(hbb_common::message_proto::ChangedNames {
            count: 1, name: "a:b".to_owned(), stored: "a_b".to_owned(), ..Default::default() }).into();
        message
    };
    remote.write_jobs.push(fs::TransferJob::new_write(6, fs::JobType::Generic, "/srv".to_owned(),
        std::env::temp_dir().join("never-written"), 0, false, true, true));
    for id in 6..100 {
        exchange(&mut remote, &mut viewer, &mut host, &changed(id)).await;
    }
    assert_eq!(remote.changed_names.keys().collect::<Vec<_>>(), [&6]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_host_cannot_choose_the_files_of_a_local_deletion() {
    let (mut viewer, mut host) = keyed_pair().await;
    for is_remote in [false, true] {
        let mut remote = remote(ConnType::FILE_TRANSFER);
        remote.remove_jobs.insert(
            9,
            RemoveJob::new(Vec::new(), "/local".to_owned(), "/", is_remote),
        );
        exchange(
            &mut remote,
            &mut viewer,
            &mut host,
            &listing(9, &["../../victim"]),
        )
        .await;
        assert_eq!(remote.remove_jobs[&9].files.len(), usize::from(is_remote));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn transfers_land_in_the_chosen_directory_under_the_listed_name() {
    let remote = remote(ConnType::FILE_TRANSFER);
    let session = &remote.handler;
    assert_eq!(
        session
            .transfer_destination("/home/u/.config/autostart/x.desktop", "/dl", true)
            .unwrap(),
        "/dl/x.desktop"
    );
    assert!(session
        .transfer_destination("/srv/..", "/dl", true)
        .is_err());
    assert_eq!(
        session
            .nested_transfer_destination("/srv/item", "/srv/item/empty", "/dl", true)
            .unwrap(),
        "/dl/item/empty"
    );
    assert!(session
        .nested_transfer_destination("/srv/item", "/srv/item/../../x", "/dl", true)
        .is_err());

    session.lc.write().unwrap().get_config().info.platform = "Windows".to_owned();
    assert_eq!(
        session
            .transfer_destination("/home/u/report.txt", "D:\\in", false)
            .unwrap(),
        "D:\\in\\report.txt"
    );
    assert_eq!(
        session
            .transfer_destination("/home/u/12:30.txt", "D:\\in", false)
            .unwrap(),
        "D:\\in\\12_30.txt"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn clipboard_text_is_shared_only_by_an_open_remote_session() {
    for (conn_type, view_only, disabled, expected) in [
        (ConnType::DEFAULT_CONN, false, false, true),
        (ConnType::DEFAULT_CONN, true, false, false),
        (ConnType::DEFAULT_CONN, false, true, false),
        (ConnType::FILE_TRANSFER, false, false, false),
        (ConnType::VIEW_CAMERA, false, false, false),
        (ConnType::TERMINAL, false, false, false),
        (ConnType::PORT_FORWARD, false, false, false),
    ] {
        let remote = remote(conn_type);
        {
            let mut lc = remote.handler.lc.write().unwrap();
            lc.get_config().view_only.v = view_only;
            lc.get_config().disable_clipboard.v = disabled;
        }
        assert_eq!(
            remote.handler.is_text_clipboard_required(),
            expected,
            "{conn_type:?} view_only={view_only} disabled={disabled}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn an_upload_uses_names_that_the_host_can_store() {
    let fixture = Fixture::new();
    let folder = fixture.0.join("folder");
    std::fs::create_dir(&folder).unwrap();
    for name in ["12:30.log", "aux.c", "plain.txt"] {
        std::fs::write(folder.join(name), name).unwrap();
    }
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = remote(ConnType::FILE_TRANSFER);
    remote
        .handler
        .lc
        .write()
        .unwrap()
        .get_config()
        .info
        .platform = "Windows".to_owned();
    remote.transfers.push(QueuedTransfer::New(NewTransfer {
        id: 1,
        r#type: fs::JobType::Generic,
        path: folder.to_str().unwrap().to_owned(),
        to: "D:\\in\\folder".to_owned(),
        file_num: 0,
        include_hidden: false,
        is_download: false,
    }));
    assert!(remote.start_next_transfer(&mut viewer).await);
    let unrelated = clip(clipboard::ClipboardFile::FormatListResponse { msg_flags: 1 });
    let sent = exchange(&mut remote, &mut viewer, &mut host, &unrelated).await;
    let [Message {
        union:
            Some(message::Union::FileAction(FileAction {
                union: Some(file_action::Union::Receive(request)),
                ..
            })),
        ..
    }] = sent.as_slice()
    else {
        panic!("not an upload: {sent:?}");
    };
    let names = |files: &[FileEntry]| {
        let mut names: Vec<_> = files.iter().map(|file| file.name.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(names(&request.files), ["12_30.log", "aux_.c", "plain.txt"]);
    // Here the files are still read under their own names.
    assert_eq!(
        names(remote.read_jobs[0].files()),
        ["12:30.log", "aux.c", "plain.txt"]
    );
    let note = remote.changed_names[&1].to_string();
    assert!(note.starts_with("2 names changed, e.g. "), "{note}");
    remote.handle_job_status(1, 0, None);
    assert!(remote.changed_names.is_empty(), "the user is told once");
}

/// A session that has just begun, with a host whose clip is that old. Returns the session and whether it has
/// asked for that clip. If it has not, it sends its own one.
async fn begun_with(age: Option<ClipAge>, change: impl FnOnce(&mut TestRemote)) -> (TestRemote, Stream, Stream, bool) {
    let (mut viewer, mut host) = keyed_pair().await;
    let mut remote = remote(ConnType::DEFAULT_CONN);
    change(&mut remote);
    remote.is_connected = false;
    let mut message = login(0);
    message.mut_login_response().mut_peer_info().clipboard_age = age.into();
    let sent = exchange(&mut remote, &mut viewer, &mut host, &message).await;
    let is_wanted = |message: &&Message| matches!(&message.union,
        Some(message::Union::ClipboardNews(news)) if news.kind.enum_value() == Ok(clipboard_news::Kind::Wanted));
    let asked = sent.iter().filter(is_wanted).count();
    assert!(asked <= 1 && remote.asked_clip.is_some() == (asked == 1));
    (remote, viewer, host, asked == 1)
}

/// What the session was told to send of the clipboard here. There is none where this runs, so nothing follows
/// the announcement of a copy.
async fn own_clip(remote: &mut TestRemote) -> Option<Option<ClipAge>> {
    let mut announced = None;
    while let Ok(Some(Ok(data))) = timeout(500, remote.receiver.recv()).await {
        let Data::Message(message) = data else { continue };
        if wire::is_nothing(&message) { return announced; }
        announced = announced.or(wire::age_of_copy(&message));
    }
    announced
}

fn age(at_least: u64, at_most: impl Into<Option<u64>>) -> Option<ClipAge> {
    Some(ClipAge { at_least, at_most: at_most.into(), ..Default::default() })
}

fn host_clip() -> Message {
    let mut message = Message::new();
    message.set_multi_clipboards(MultiClipboards { clipboards: vec![Clipboard { content: b"office".to_vec().into(),
        ..Default::default() }], ..Default::default() });
    message
}

const MINUTE: u64 = 60_000;

#[tokio::test(flavor = "current_thread")]
async fn the_newest_of_two_clips_wins_when_a_session_begins() {
    use crate::clipboard::age::testing;
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    type Own = fn();
    let hours_ago: Own = || testing::copied(120 * MINUTE as i64);
    let just_now: Own = || testing::copied(1_000);
    let before_start: Own = || testing::there_for(MINUTE as i64);
    for (host, own, asks) in [
        (age(40 * MINUTE, 40 * MINUTE), hours_ago, true),
        (age(40 * MINUTE, 40 * MINUTE), just_now, false),
        (age(40 * MINUTE, 40 * MINUTE), before_start, false),
        (age(1_000, 1_000), before_start, true),
        // Somebody at the host may have copied it long ago.
        (age(0, None), hours_ago, false),
        (age(0, None), testing::nothing, true),
        // A host without a clip, with an earlier version, or with the clipboard off.
        (None, hours_ago, false),
        (None, testing::nothing, false),
        (age(40 * MINUTE, 40 * MINUTE), testing::unknown, false),
    ] {
        own();
        let (mut remote, _viewer, _host, asked) = begun_with(host.clone(), |_| {}).await;
        assert_eq!(asked, asks, "{host:?}");
        // Never both, and never none.
        assert_eq!(own_clip(&mut remote).await.is_none(), asks, "{host:?}");
    }
    // The own clip tells its age, so that it does not get younger over there.
    testing::copied(5 * MINUTE as i64);
    let (mut remote, ..) = begun_with(None, |_| {}).await;
    let told = own_clip(&mut remote).await.unwrap().unwrap();
    assert!((5 * MINUTE..6 * MINUTE).contains(&told.at_least) && told.at_most == Some(told.at_least));
}

#[tokio::test(flavor = "current_thread")]
async fn a_session_without_a_clipboard_asks_for_nothing() {
    use crate::clipboard::age::testing;
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    testing::nothing();
    let view_only = |remote: &mut TestRemote| remote.handler.lc.write().unwrap().get_config().view_only.v = true;
    let switched_off = |remote: &mut TestRemote| {
        let mut lc = remote.handler.lc.write().unwrap();
        lc.get_config().disable_clipboard.v = true;
        lc.get_config().enable_file_copy_paste.v = false;
    };
    let refused = |remote: &mut TestRemote| {
        *remote.handler.server_clipboard_enabled.write().unwrap() = false;
        *remote.handler.server_file_transfer_enabled.write().unwrap() = false;
    };
    for closed in [&view_only as &dyn Fn(&mut TestRemote), &switched_off, &refused] {
        let (mut remote, _viewer, _host, asked) = begun_with(age(1, 1), closed).await;
        assert!(!asked && own_clip(&mut remote).await.is_none());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_clip_of_the_host_comes_only_if_it_is_still_the_newest() {
    use crate::clipboard::age::{self, testing};
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let nothing = wire::news(clipboard_news::Kind::Nothing);
    let files = clip(crate::clipboard_file::unix_file_clip::get_format_list());
    for (answer, copied_meanwhile) in [(host_clip(), false), (host_clip(), true), (files.clone(), false), (files, true),
        (nothing, false)] {
        testing::copied(120 * MINUTE as i64);
        let (mut remote, mut viewer, mut host, asked) = begun_with(age(40 * MINUTE, 40 * MINUTE), |remote| {
            // Each clip is one that the user has not been told of.
            remote.handler.lc.write().unwrap().id = format!("host-{:016x}", hbb_common::rand::random::<u64>());
        }).await;
        assert!(asked);
        if copied_meanwhile { testing::copied(0); }
        let sent = exchange(&mut remote, &mut viewer, &mut host, &answer).await;
        assert!(remote.asked_clip.is_none());
        let here = age::of_clip().unwrap().at_most.unwrap();
        let toasts = remote.handler.ui_handler.take_toasts();
        if wire::is_nothing(&answer) {
            // Then the host gets what is here, although it is older.
            assert!(own_clip(&mut remote).await.is_some() && toasts.is_empty() && here >= 120 * MINUTE);
        } else if copied_meanwhile {
            assert!(sent.is_empty() && toasts.is_empty() && here < MINUTE, "{sent:?}");
        } else {
            assert_eq!(toasts, ["What was copied on the remote computer 40 minutes ago can be pasted here now."]);
            assert!((40 * MINUTE..41 * MINUTE).contains(&here), "it has become younger or older");
            assert!(own_clip(&mut remote).await.is_none());
            // The next one is new, and needs no words.
            let _ = exchange(&mut remote, &mut viewer, &mut host, &host_clip()).await;
            assert!(age::of_clip().unwrap().at_most.unwrap() < MINUTE && remote.handler.ui_handler.take_toasts().is_empty());
        }
    }
}

/// It may list a large folder for minutes, or a stalled line holds up a large picture. The older clip from here
/// must not replace the newer one meanwhile.
#[tokio::test(flavor = "current_thread")]
async fn only_a_host_with_nothing_gets_the_older_clip() {
    use crate::clipboard::age::testing;
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let files = crate::clipboard_file::unix_file_clip::get_format_list();
    let mut part = Message::new();
    part.set_clipboard_part(ClipboardPart { clip: 1, size: 100, data: vec![0; 10].into(), ..Default::default() });
    testing::copied(120 * MINUTE as i64);
    let (mut remote, mut viewer, mut host, asked) = begun_with(age(40 * MINUTE, 40 * MINUTE), |_| {}).await;
    assert!(asked);
    for heard in [wire::news_of_copy(age(40 * MINUTE, 40 * MINUTE).unwrap()), part] {
        assert!(exchange(&mut remote, &mut viewer, &mut host, &heard).await.is_empty());
        remote.handle_local_clipboard_msg(&mut viewer, files.clone()).await;
        remote.announce_waiting_files(&mut viewer).await;
        assert!(remote.asked_clip.is_some() && own_clip(&mut remote).await.is_none());
    }
    let nothing = wire::news(clipboard_news::Kind::Nothing);
    assert!(exchange(&mut remote, &mut viewer, &mut host, &nothing).await.is_empty());
    assert!(remote.asked_clip.is_none() && own_clip(&mut remote).await.is_some());
}

/// A large clip of the host is on its way when the user copies something here, and then something else there.
#[tokio::test(flavor = "current_thread")]
async fn a_new_copy_of_the_host_is_not_as_old_as_the_one_before() {
    use crate::clipboard::age::{self as ages, testing};
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let files = clip(crate::clipboard_file::unix_file_clip::get_format_list());
    for (copy, is_announced) in [(host_clip(), true), (files, true), (host_clip(), false)] {
        testing::copied(120 * MINUTE as i64);
        let (mut remote, mut viewer, mut host, asked) = begun_with(age(40 * MINUTE, 40 * MINUTE), |_| {}).await;
        assert!(asked);
        let told = wire::news_of_copy(age(40 * MINUTE, 40 * MINUTE).unwrap());
        let _ = exchange(&mut remote, &mut viewer, &mut host, &told).await;
        testing::copied(10_000);
        if is_announced {
            let _ = exchange(&mut remote, &mut viewer, &mut host, &wire::news(clipboard_news::Kind::Copied)).await;
        }
        let _ = exchange(&mut remote, &mut viewer, &mut host, &copy).await;
        // Without the announcement it is the earlier one.
        assert_eq!(ages::of_clip().unwrap().at_most.unwrap() < 5_000, is_announced);
    }
}

/// Something else can have been copied at the host since it has named the age of its clip.
#[tokio::test(flavor = "current_thread")]
async fn what_the_host_has_said_last_counts() {
    use crate::clipboard::age::{self as ages, testing};
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let files = crate::clipboard_file::unix_file_clip::get_format_list();
    for (told, expected) in [(age(5 * MINUTE, 5 * MINUTE), 5 * MINUTE), (None, 0)] {
        testing::copied(120 * MINUTE as i64);
        let (mut remote, mut viewer, mut host, asked) = begun_with(age(40 * MINUTE, 40 * MINUTE), |remote| {
            remote.handler.lc.write().unwrap().id = format!("host-{:016x}", hbb_common::rand::random::<u64>());
        }).await;
        assert!(asked);
        remote.handle_local_clipboard_msg(&mut viewer, files.clone()).await;
        let news = told.clone().map_or_else(|| wire::news(clipboard_news::Kind::Copied), wire::news_of_copy);
        assert!(exchange(&mut remote, &mut viewer, &mut host, &news).await.is_empty());
        // The files here are older than a copy that was just made there.
        assert_eq!(remote.unannounced_files.is_some(), told.is_some());
        let _ = exchange(&mut remote, &mut viewer, &mut host, &host_clip()).await;
        let here = ages::of_clip().unwrap().at_most.unwrap();
        assert!((expected..expected + MINUTE).contains(&here), "{here}");
        assert_eq!(remote.handler.ui_handler.take_toasts().len(), usize::from(told.is_some()));
        assert!(own_clip(&mut remote).await.is_none());
    }
}

/// It has copied a drawing, for example, in a form that no session carries. The older clip from here would
/// destroy it.
#[tokio::test(flavor = "current_thread")]
async fn a_newer_clip_that_the_host_cannot_send_stays_there() {
    use crate::clipboard::age::testing;
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let files = crate::clipboard_file::unix_file_clip::get_format_list();
    let answer = wire::nothing_to_give(age(40 * MINUTE, 40 * MINUTE));
    for copied_meanwhile in [false, true] {
        testing::copied(120 * MINUTE as i64);
        let (mut remote, mut viewer, mut host, asked) = begun_with(age(40 * MINUTE, 40 * MINUTE), |_| {}).await;
        assert!(asked);
        remote.handle_local_clipboard_msg(&mut viewer, files.clone()).await;
        if copied_meanwhile { testing::copied(0); }
        assert!(exchange(&mut remote, &mut viewer, &mut host, &answer).await.is_empty());
        assert!(remote.asked_clip.is_none() && own_clip(&mut remote).await.is_none());
        // Only the files that were copied before that are given up.
        assert_eq!(remote.unannounced_files.is_some(), copied_meanwhile);
        // The host has only said that no files are there, and the answer to an earlier question still comes.
        let _ = exchange(&mut remote, &mut viewer, &mut host, &host_clip()).await;
        let here = crate::clipboard::age::of_clip().unwrap().at_most.unwrap();
        let expected = if copied_meanwhile { 0 } else { 40 * MINUTE };
        assert!((expected..expected + MINUTE).contains(&here), "{here}");
    }
}

/// The connection manager of a Windows host makes a Windows viewer announce its files when a session begins.
#[tokio::test(flavor = "current_thread")]
async fn older_files_wait_for_the_clip_of_the_host() {
    use crate::clipboard::age::testing;
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let files = crate::clipboard_file::unix_file_clip::get_format_list();
    for host_has_clip in [true, false] {
        testing::copied(120 * MINUTE as i64);
        let (mut remote, mut viewer, mut host, asked) = begun_with(age(40 * MINUTE, 40 * MINUTE), |_| {}).await;
        assert!(asked);
        remote.handle_local_clipboard_msg(&mut viewer, files.clone()).await;
        remote.announce_waiting_files(&mut viewer).await;
        let answer = if host_has_clip { host_clip() } else { wire::news(clipboard_news::Kind::Nothing) };
        assert!(exchange(&mut remote, &mut viewer, &mut host, &answer).await.is_empty());
        remote.announce_waiting_files(&mut viewer).await;
        time::sleep(Duration::from_millis(600)).await;
        remote.announce_waiting_files(&mut viewer).await;
        let sent = exchange(&mut remote, &mut viewer, &mut host, &wire::news(clipboard_news::Kind::Nothing)).await;
        assert_eq!(sent, if host_has_clip { vec![] } else { vec![clip(files.clone())] });
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_user_hears_of_a_clip_once_and_not_after_each_reconnect() {
    use crate::clipboard::age::testing;
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    for (host, told) in [("office", 1), ("office", 0), ("server", 1), ("office", 0)] {
        // The clip was taken from the clipboard when the network was gone.
        testing::nothing();
        let (mut remote, mut viewer, mut host_side, asked) = begun_with(age(40 * MINUTE, 40 * MINUTE), |remote| {
            remote.handler.lc.write().unwrap().id = format!("told-once-{host}");
        }).await;
        assert!(asked);
        let _ = exchange(&mut remote, &mut viewer, &mut host_side, &host_clip()).await;
        assert_eq!(remote.handler.ui_handler.take_toasts().len(), told, "{host}");
    }
}

/// What the user copies while the host is asked goes there at once, and a paste there waits for nothing else.
#[tokio::test(flavor = "current_thread")]
async fn files_copied_while_the_host_is_asked_go_at_once() {
    use crate::clipboard::age::testing;
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    testing::copied(120 * MINUTE as i64);
    let (mut remote, mut viewer, mut host, asked) = begun_with(age(40 * MINUTE, 40 * MINUTE), |_| {}).await;
    assert!(asked);
    testing::copied(0);
    let files = crate::clipboard_file::unix_file_clip::get_format_list();
    remote.handle_local_clipboard_msg(&mut viewer, files.clone()).await;
    let unrelated = clip(clipboard::ClipboardFile::FormatListResponse { msg_flags: 1 });
    assert_eq!(exchange(&mut remote, &mut viewer, &mut host, &unrelated).await, [clip(files)]);
}

/// The host brings files that were copied there while this session could not have them.
#[tokio::test(flavor = "current_thread")]
async fn files_that_come_late_do_not_replace_a_newer_copy() {
    use crate::clipboard::age::{self as ages, testing};
    let _turn = crate::clipboard::file_exchange_tests::ROUTES.lock().unwrap();
    let files = clip(crate::clipboard_file::unix_file_clip::get_format_list());
    for (own_age, taken) in [(120 * MINUTE, true), (MINUTE, false)] {
        testing::copied(own_age as i64);
        let (mut remote, mut viewer, mut host, asked) = begun_with(None, |_| {}).await;
        assert!(!asked && own_clip(&mut remote).await.is_some());
        let news = wire::news_of_copy(age(40 * MINUTE, 40 * MINUTE).unwrap());
        assert!(exchange(&mut remote, &mut viewer, &mut host, &news).await.is_empty());
        let _ = exchange(&mut remote, &mut viewer, &mut host, &files).await;
        let here = ages::of_clip().unwrap().at_most.unwrap();
        let expected = if taken { 40 * MINUTE } else { own_age };
        assert!((expected..expected + MINUTE).contains(&here), "{here}");
        // Nobody has asked, so nobody is told, and what comes next is new.
        assert!(remote.handler.ui_handler.take_toasts().is_empty() && remote.told_clip.is_none());
        let _ = exchange(&mut remote, &mut viewer, &mut host, &host_clip()).await;
        assert!(ages::of_clip().unwrap().at_most.unwrap() < MINUTE);
    }
}

#[tokio::test]
async fn a_host_names_its_network_cards_once_and_only_a_few_count() {
    let mut remote = remote(ConnType::DEFAULT_CONN);
    let (mut viewer, mut host) = keyed_pair().await;
    let cards = |first: u8, count: u8| {
        let mut cards = NetworkCards::new();
        for last in first..first + count {
            cards.cards.push(NetworkCard {
                address: vec![2, 0, 0, 0, 0, last].into(),
                ..Default::default()
            });
        }
        // The address of a group, and one that is as long as a message can be.
        cards.cards.insert(0, NetworkCard { address: vec![0xff; 6].into(), ..Default::default() });
        cards.cards.insert(0, NetworkCard { address: vec![2; 60_000].into(), ..Default::default() });
        let mut misc = Misc::new();
        misc.set_network_cards(cards);
        let mut message = Message::new();
        message.set_misc(misc);
        message
    };
    let known = |remote: &TestRemote| -> Vec<String> {
        let lc = remote.handler.lc.read().unwrap();
        lc.network_cards.iter().map(|card| card.address.clone()).collect()
    };
    let sent = exchange(&mut remote, &mut viewer, &mut host, &cards(1, 200)).await;
    assert!(sent.is_empty());
    let first = known(&remote);
    assert_eq!((first.len(), first[0].as_str()), (8, "02:00:00:00:00:01"));
    // Each time it could write a file of the viewer, so it has one word for each connection.
    exchange(&mut remote, &mut viewer, &mut host, &cards(100, 3)).await;
    assert_eq!(known(&remote), first);
}
