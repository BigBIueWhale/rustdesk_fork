use super::host_end_tests::{credential_turn, put_in_force, renew_lease};
use super::*;
use hbb_common::{cpace::DirectionalKeys, tcp::FramedStream, tokio::net::TcpListener};
use scrap::{codec::Encoder, CodecFormat};
use video_service::SHARED_VIDEO_TEST;

fn session_key(id: i32) -> SessionKey {
    SessionKey {
        peer_id: "session-type-test".to_owned(),
        name: String::new(),
        session_id: id as u64,
    }
}

async fn session_owner(id: i32, conn_type: AuthConnType) -> raii::AuthedConnID {
    let token = format!("session-type-test-{id}");
    raii::AuthedConnID::new(id, conn_type, session_key(id), token, false, false)
        .await
        .unwrap()
}

/// Both ends of a keyed connection, first the viewer's. They take messages of up to so many bytes.
pub(super) async fn keyed_pair(longest: usize) -> (FramedStream, FramedStream) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    keyed_pair_by(listener, addr, longest).await
}

/// The same with a viewer that connects to `addr`, from where the way leads to the listener.
pub(super) async fn keyed_pair_by(
    listener: TcpListener,
    addr: SocketAddr,
    longest: usize,
) -> (FramedStream, FramedStream) {
    let (peer, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
    let (peer, stream) = (peer.unwrap(), accepted.unwrap().0);
    // As in the program. Otherwise every small message waits 40 ms for the one before it.
    peer.set_nodelay(true).unwrap();
    stream.set_nodelay(true).unwrap();
    let mut peer = FramedStream::from(peer, addr);
    let mut stream = FramedStream::from(stream, addr);
    for (stream, send, recv) in [(&mut peer, 1, 2), (&mut stream, 2, 1)] {
        stream.set_max_packet_length(longest);
        stream.set_session_keys(DirectionalKeys {
            send: [send; 32],
            recv: [recv; 32],
        });
    }
    (peer, stream)
}

/// A connection that was keyed with the credential in force and has not logged in, and its peer's end.
pub(super) async fn connection(id: i32) -> (Connection, ConnectionMailboxes, FramedStream) {
    let (peer, stream) = keyed_pair(4_096).await;
    let (conn, mailboxes) = connection_over(stream, id);
    (conn, mailboxes, peer)
}

pub(super) fn connection_over(stream: FramedStream, id: i32) -> (Connection, ConnectionMailboxes) {
    let (mut conn, mailboxes) = Connection::new(
        super::super::Stream::Tcp(stream),
        id,
        super::super::ServerPtrWeak::new(),
        None,
        Config::read_permanent_password_credential_snapshot().generation(),
        None,
    );
    conn.session_place = SessionPlace::reserve(id);
    (conn, mailboxes)
}

pub(super) async fn next_message(peer: &mut FramedStream) -> Option<Message> {
    let frame = time::timeout(Duration::from_millis(500), peer.next())
        .await
        .ok()??
        .unwrap();
    Some(Message::parse_from_bytes(&frame).unwrap())
}

#[tokio::test]
async fn only_a_published_video_session_leases_a_share_of_the_video() {
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    let recording = || video_service::VIDEO_QOS.lock().unwrap().record();

    let mut files = session_owner(5_000_001, AuthConnType::FileTransfer).await;
    files.commit_publication().unwrap();
    files.open_video_peer(None);
    assert!(files.video_peer().is_none());
    drop(files);

    let mut camera = session_owner(5_000_002, AuthConnType::ViewCamera).await;
    camera.open_video_peer(None);
    assert!(camera.video_peer().is_none(), "not published yet");
    camera.commit_publication().unwrap();
    camera.open_video_peer(None);
    camera
        .video_peer_mut()
        .unwrap()
        .set_recording(true, Instant::now());
    assert_eq!(Encoder::negotiated_codec(), CodecFormat::VP9);
    assert!(recording());

    drop(camera);
    assert_eq!(Encoder::negotiated_codec(), CodecFormat::Unknown);
    assert!(!recording());
}

#[tokio::test]
async fn a_second_login_ends_the_session_and_changes_nothing() {
    let (mut conn, _mailboxes, _peer) = connection(5_000_003).await;
    conn.lr.version = "first".to_owned();
    conn.authorized = true;

    let mut login = Message::new();
    login.set_login_request(LoginRequest {
        version: "second".to_owned(),
        video_frame_receipt_version: VIDEO_FRAME_RECEIPT_VERSION,
        ..Default::default()
    });
    assert!(!conn.on_message(login).await);
    assert!(conn.closed);
    assert_eq!(conn.lr.version, "first");
    assert!(conn.options_in_login.is_none());
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tokio::test]
async fn input_from_before_an_outage_is_not_carried_out_after_it() {
    let id = 5_000_005;
    let (mut conn, _mailboxes, _peer) = connection(id).await;
    let mut owner = session_owner(id, AuthConnType::Remote).await;
    owner.commit_publication().unwrap();
    conn.authed_conn_id = Some(owner);
    conn.authorized = true;
    let queued = |conn: &Connection| conn.tx_input.queued_bytes.load(Ordering::Acquire);
    let key = |down| {
        let mut key = KeyEvent { down, ..Default::default() };
        key.set_control_key(ControlKey::Delete);
        let mut message = Message::new();
        message.set_key_event(key);
        message
    };

    let start = Instant::now();
    let mut probe = 0;
    for second in 0..4 {
        let now = start + Duration::from_secs(second);
        probe = conn.latency_probe.on_timer(now).unwrap().unwrap_or(probe);
    }
    assert!(conn.latency_probe.peer_is_silent());
    conn.latency_probe.peer_was_heard();
    assert!(conn.on_message(key(true)).await);
    assert_eq!(queued(&conn), 0, "it was typed into what was there before");
    assert!(conn.on_message(key(false)).await);
    let released = queued(&conn);
    assert!(released > 0, "letting go is never too late");

    let mut answer = Message::new();
    answer.set_test_delay(TestDelay { time: probe, ..Default::default() });
    assert!(conn.on_message(answer).await);
    assert!(conn.on_message(key(true)).await);
    assert!(queued(&conn) > released);
}

#[tokio::test]
async fn only_a_remote_session_keeps_the_clipboard() {
    for (offset, (conn_type, clipboard, file)) in [
        (AuthConnType::Remote, true, true),
        (AuthConnType::FileTransfer, false, true),
        (AuthConnType::ViewCamera, false, false),
        (AuthConnType::Terminal, false, false),
        (AuthConnType::PortForward, false, false),
    ]
    .into_iter()
    .enumerate()
    {
        let (mut conn, _mailboxes, _peer) = connection(5_000_010 + offset as i32).await;
        conn.clipboard = true;
        conn.file = true;
        conn.enable_file_transfer = true;
        conn.confine_capabilities_to_conn_type(conn_type);
        let kept = (conn.clipboard, conn.file);
        assert_eq!(kept, (clipboard, file), "{conn_type:?}");
        #[cfg(feature = "unix-file-copy-paste")]
        assert_eq!(conn.can_sub_file_clipboard_service(), clipboard);
    }
}

#[cfg(feature = "unix-file-copy-paste")]
#[tokio::test]
async fn a_paste_ends_at_once_if_the_host_does_not_serve_it() {
    let id = 5_000_030;
    let asks = |cb_requested| clip_2_msg(clipboard::ClipboardFile::FileContentsRequest {
        stream_id: 5, list_index: 0, dw_flags: 2, n_position_low: 0, n_position_high: 0, cb_requested,
        have_clip_data_id: false, clip_data_id: 0,
    });
    let list = || clip_2_msg(clipboard::ClipboardFile::FormatDataRequest { requested_format_id: 1 });
    let refused = |message: &Message| match message.union.as_ref() {
        Some(message::Union::Cliprdr(clip)) => match clip.union.as_ref() {
            Some(cliprdr::Union::FileContentsResponse(answer)) =>
                (answer.stream_id, answer.msg_flags, answer.requested_data.len()) == (5, clipboard::RESPONSE_FAIL, 0),
            Some(cliprdr::Union::FormatDataResponse(answer)) =>
                (answer.msg_flags, answer.format_data.len()) == (clipboard::RESPONSE_FAIL, 0),
            _ => false,
        },
        _ => false,
    };
    // Clipboard and files as the host allows them, and files as the viewer wants them.
    for (offset, (clipboard, file, wanted)) in [(false, true, true), (true, false, true), (true, true, false)]
        .into_iter().enumerate()
    {
        let (mut conn, _mailboxes, mut peer) = connection(id + offset as i32).await;
        conn.lr.version = "1.4.7".to_owned();
        (conn.clipboard, conn.file, conn.enable_file_transfer) = (clipboard, file, wanted);
        conn.authorized = true;
        conn.enter_registry(raii::AuthedConnID::published_for_test(id + offset as i32, AuthConnType::Remote));
        for request in [list(), asks(4096), asks(i32::MAX)] {
            assert!(conn.on_message(request).await);
            let answer = next_message(&mut peer).await.expect("an answer");
            assert!(refused(&answer), "{answer:?}");
        }
        assert!(next_message(&mut peer).await.is_none(), "one answer each");
    }
    // A session of another type has no clipboard and pastes nothing.
    let (mut conn, _mailboxes, mut peer) = connection(id + 10).await;
    conn.authorized = true;
    conn.enter_registry(raii::AuthedConnID::published_for_test(id + 10, AuthConnType::Terminal));
    for request in [list(), asks(4096), asks(i32::MAX)] {
        assert!(conn.on_message(request).await);
    }
    assert!(next_message(&mut peer).await.is_none());
}

#[tokio::test]
async fn a_viewer_without_a_codec_is_told_once() {
    let _turn = SHARED_VIDEO_TEST.lock().unwrap();
    let vp8 = SupportedDecoding {
        ability_vp8: 1,
        ..Default::default()
    };
    let other = VideoPeer::open(5_000_020, Some(vp8));

    let (mut conn, _mailboxes, mut peer) = connection(5_000_021).await;
    let mut owner = session_owner(5_000_021, AuthConnType::ViewCamera).await;
    owner.commit_publication().unwrap();
    owner.open_video_peer(None);
    conn.authed_conn_id = Some(owner);

    conn.explain_missing_picture().await;
    let message = next_message(&mut peer).await.unwrap();
    assert!(message.has_message_box());
    conn.explain_missing_picture().await;
    assert!(next_message(&mut peer).await.is_none());

    drop(other);
    conn.explain_missing_picture().await;
    assert!(next_message(&mut peer).await.is_none());
}

/// The host itself runs as the system, and Windows shows it a clipboard with files as an empty one. So it asks the
/// connection manager first, and only then for text and pictures.
#[cfg(target_os = "windows")]
#[tokio::test]
async fn the_manager_looks_for_files_before_the_viewer_gets_a_clip() {
    use crate::clipboard::wire;
    crate::clipboard::age::testing::copied(0);
    let (mut conn, _mailboxes, mut peer) = connection(6_400_011).await;
    conn.authorized = true;
    conn.enter_registry(raii::AuthedConnID::published_for_test(6_400_011, AuthConnType::Remote));
    (conn.clipboard, conn.file, conn.keyboard, conn.services_subed) = (true, true, true, true);
    let mut queue = conn.start_cm_ipc_para.take().unwrap().rx_to_cm;
    let wanted = wire::news(clipboard_news::Kind::Wanted);
    // Nothing is there at all, and the viewer sends its own clip.
    assert!(conn.on_message(wanted.clone()).await);
    assert!(matches!(queue.try_recv(), Ok(ipc::Data::AnnounceCopiedFiles)));
    assert!(wire::age_of_copy(&next_message(&mut peer).await.unwrap()).is_some());
    // What the manager says comes this way, and a kind that is not known there ends the session.
    let (manager, _session) = crate::ui_cm_interface::cm_egress_channel();
    assert!(manager.send(ipc::Data::NoCopiedFiles { is_empty: true }).is_ok());
    conn.on_no_copied_files(true).await;
    assert!(wire::is_nothing(&next_message(&mut peer).await.unwrap()));
    // Something else is there, for which the thread of the clipboard asks.
    assert!(conn.on_message(wanted).await);
    assert!(wire::age_of_copy(&next_message(&mut peer).await.unwrap()).is_some());
    conn.on_no_copied_files(false).await;
    assert!(next_message(&mut peer).await.is_none());
    assert!(crate::server::clipboard_service::is_asked_by(6_400_011));
    // The files were offered without a question. There are none any more.
    conn.on_no_copied_files(true).await;
    let answer = next_message(&mut peer).await.unwrap();
    assert!(wire::is_nothing(&answer) && wire::age_of_kept_clip(&answer).is_none());
    // Files that the viewer may have from now on take no question away.
    while queue.try_recv().is_ok() {}
    assert!(conn.on_message(wire::news(clipboard_news::Kind::Wanted)).await);
    assert!(matches!(queue.try_recv(), Ok(ipc::Data::AnnounceCopiedFiles)));
    let ten_minutes = 600_000;
    conn.login_time = age::announced(Some(&ClipAge { at_least: ten_minutes, at_most: Some(ten_minutes), ..Default::default() }));
    conn.enable_file_transfer = true;
    crate::clipboard::age::testing::copied(0);
    conn.offer_files_copied_meanwhile().await;
    assert!(matches!(queue.try_recv(), Ok(ipc::Data::AnnounceCopiedFiles)));
    conn.on_no_copied_files(false).await;
    assert!(crate::server::clipboard_service::is_asked_by(6_400_011));
    // The manager was asked twice. Its second answer comes while the clip may still be on its way, and does not make the
    // viewer send its older one.
    while next_message(&mut peer).await.is_some() {}
    conn.on_no_copied_files(false).await;
    assert!(!crate::server::clipboard_service::is_asked_by(6_400_011));
    assert!(wire::age_of_kept_clip(&next_message(&mut peer).await.unwrap()).is_some());
    // A manager that is lost takes the question with it, but only as long as it has not answered.
    while queue.try_recv().is_ok() {}
    assert!(conn.on_message(wire::news(clipboard_news::Kind::Wanted)).await);
    assert!(matches!(queue.try_recv(), Ok(ipc::Data::AnnounceCopiedFiles)));
    conn.on_cm_lost().await;
    assert!(matches!(queue.try_recv(), Ok(ipc::Data::AnnounceCopiedFiles)));
    conn.on_copied_files_follow();
    conn.on_cm_lost().await;
    assert!(queue.try_recv().is_err());
    // The list that follows is the answer. The next one is a new copy, and the viewer hears that first.
    while next_message(&mut peer).await.is_some() {}
    for is_answer in [true, false] {
        conn.on_cm_clip(clipboard::ClipboardFile::FormatList { format_list: vec![(1, "FileGroupDescriptorW".to_owned())] }).await;
        let mut message = next_message(&mut peer).await.unwrap();
        if !is_answer {
            assert!(wire::age_of_copy(&message).unwrap().is_none());
            message = next_message(&mut peer).await.unwrap();
        }
        assert!(wire::brings_copy(&message), "{message:?}");
    }
}

/// A locked computer keeps its clipboard closed to everybody, and nobody sits there. The viewer's question waits
/// until it opens, unless the viewer has copied something newer itself.
#[cfg(target_os = "windows")]
#[tokio::test]
async fn a_question_waits_for_a_closed_clipboard() {
    use crate::clipboard::wire;
    crate::clipboard::age::testing::copied(20 * 60_000);
    let (mut conn, _mailboxes, mut peer) = connection(6_400_012).await;
    conn.authorized = true;
    conn.enter_registry(raii::AuthedConnID::published_for_test(6_400_012, AuthConnType::Remote));
    (conn.clipboard, conn.file, conn.keyboard, conn.services_subed) = (true, true, true, true);
    let mut queue = conn.start_cm_ipc_para.take().unwrap().rx_to_cm;
    let mut asked = move || {
        std::iter::from_fn(|| queue.try_recv().ok()).filter(|data| matches!(data, ipc::Data::AnnounceCopiedFiles)).count()
    };
    assert!(conn.on_message(wire::news(clipboard_news::Kind::Wanted)).await);
    assert_eq!(asked(), 1);
    conn.look_again().await;
    assert_eq!(asked(), 0, "nothing is closed");
    for _ in 0..3 {
        conn.on_clipboard_closed();
        conn.on_clipboard_closed();
        conn.look_again().await;
        conn.look_again().await;
        assert_eq!(asked(), 1);
    }
    // The viewer has heard how old the clip is, and nothing that would make it send its own.
    assert!(wire::age_of_copy(&next_message(&mut peer).await.unwrap()).is_some());
    assert!(next_message(&mut peer).await.is_none());
    assert!(conn.wants_clip);
    // Something newer comes from the viewer. It wants nothing older any more.
    conn.on_clipboard_closed();
    let mut message = Message::new();
    message.set_multi_clipboards(MultiClipboards { clipboards: vec![Clipboard { content: b"home".to_vec().into(),
        ..Default::default() }], ..Default::default() });
    assert!(conn.on_message(message).await);
    conn.look_again().await;
    assert_eq!((asked(), conn.wants_clip), (0, false));
}

/// The files that a viewer copies while there is no connection manager wait in the session, because it alone
/// knows whether something else was copied after them.
#[cfg(target_os = "windows")]
#[tokio::test]
async fn copied_files_wait_for_a_manager_until_something_else_is_copied() {
    use clipboard::ClipboardFile::{FormatList, MonitorReady};
    for is_text_copied in [false, true] {
        let id = 6_400_001 + i32::from(is_text_copied);
        let (mut conn, _mailboxes, _peer) = connection(id).await;
        conn.authorized = true;
        conn.enter_registry(raii::AuthedConnID::published_for_test(id, AuthConnType::Remote));
        (conn.clipboard, conn.file) = (true, true);
        let mut queue = conn.start_cm_ipc_para.take().unwrap().rx_to_cm;
        for is_first in [true, false] {
            if !is_first {
                conn.on_cm_lost().await;
            }
            let list = FormatList { format_list: vec![(1, "FileGroupDescriptorW".to_owned())] };
            assert!(conn.on_message(clip_2_msg(list)).await);
            assert!(queue.try_recv().is_err(), "the list is in the queue");
            if is_text_copied {
                conn.viewer_files.are_replaced();
            }
            conn.on_cm_clip(MonitorReady).await;
            let told = queue.try_recv();
            assert_eq!(matches!(told, Ok(ipc::Data::ClipboardFile(FormatList { .. }))), !is_text_copied);
        }
    }
}

/// A file session that serves. Its messages can be as long as a block of a file.
async fn file_session(id: i32) -> (Connection, ConnectionMailboxes, FramedStream) {
    let (peer, stream) = keyed_pair(1024 * 1024).await;
    let (conn, mailboxes) = file_session_over(stream, id);
    (conn, mailboxes, peer)
}

/// Like those of all present viewers: the session outlives its connection. So a message counts as written when it is
/// kept for the next one. Somebody has to hold `credential_turn`.
async fn moving_file_session(id: i32) -> (Connection, ConnectionMailboxes, FramedStream) {
    use crate::common::moving_kind::FILES;
    put_in_force(7);
    renew_lease();
    let (mut peer, mut stream) = keyed_pair(1024 * 1024).await;
    let generation = Config::read_permanent_password_credential_snapshot().generation();
    stream.move_as_host(FILES, Config::permanent_password_in_force_at(generation).unwrap()).unwrap();
    peer.move_as_viewer(FILES).unwrap();
    let (mut conn, mailboxes) = file_session_over(stream, id);
    conn.moving = Some((FILES, conn.stream.signals()));
    (conn, mailboxes, peer)
}

fn file_session_over(stream: FramedStream, id: i32) -> (Connection, ConnectionMailboxes) {
    let (mut conn, mailboxes) = connection_over(stream, id);
    conn.lr.version = "1.4.7".to_owned();
    conn.authorized = true;
    conn.file = true;
    conn.file_transfer = Some((String::new(), false));
    conn.enter_registry(raii::AuthedConnID::published_for_test(id, AuthConnType::FileTransfer));
    (conn, mailboxes)
}

/// The connection manager reads one file for job 17.
fn let_manager_read(conn: &mut Connection) -> mpsc::Receiver<ipc::Data> {
    conn.cm_file_login_published = true;
    conn.cm_read_jobs.insert(17, CmReadAuthority {
        generation: 4,
        path: String::new(),
        phase: CmReadPhase::Reading { file_num: 0 },
        first_file_num: 0,
        file_count: Some(1),
        list_goes_on: false,
        ahead: false,
    });
    conn.start_cm_ipc_para.take().unwrap().rx_to_cm
}

fn serve_files(conn: Connection, mailboxes: ConnectionMailboxes) -> tokio::task::JoinHandle<()> {
    let addr = SocketAddr::from(([127, 0, 0, 1], 1));
    tokio::spawn(conn.serve(mailboxes, addr, hbb_common::tokio_util::sync::CancellationToken::new()))
}

/// The next answer about files, or none if it does not come soon.
async fn next_file_response(peer: &mut FramedStream) -> Option<file_response::Union> {
    loop {
        if let Some(message::Union::FileResponse(response)) = next_message(peer).await?.union {
            return response.union;
        }
    }
}

#[tokio::test]
async fn a_folder_is_sent_without_waiting_for_a_clock() {
    use crate::receive_test::{assert_folder, folder_of_all_sizes, Receiver};
    const FILES: usize = 50;
    let (folder, contents) = folder_of_all_sizes(FILES);
    // An older viewer does not answer for files that are announced before their turn.
    for (ahead, id) in [(true, 5_000_060), (false, 5_000_059)] {
        let to = folder.with_extension(if ahead { "ahead" } else { "to" });
        let (mut conn, mailboxes, mut peer) = file_session(id).await;
        // The connection manager takes what the window there shows.
        let mut commands = conn.start_cm_ipc_para.take().unwrap().rx_to_cm;
        let logs = tokio::spawn(async move {
            let mut logs = 0;
            while let Some(command) = commands.recv().await {
                logs += usize::from(matches!(command, ipc::Data::FileTransferLog(_)));
            }
            logs
        });
        let started = Instant::now();
        let session = serve_files(conn, mailboxes);
        let path = folder.to_string_lossy().into_owned();
        let mut request = fs::new_send(17, JobType::Generic, path, 0, true, String::new());
        request.mut_file_action().mut_send().ahead = ahead;
        peer.send(&request).await.unwrap();
        // In a test the clock of the files stands still, so nothing here comes from it.
        let mut receiver = Receiver::new(17, &to);
        while receiver.end.is_none() {
            let response = next_file_response(&mut peer).await.expect("the host stands still");
            if let Some(answer) = receiver.take(FileResponse { union: Some(response), ..Default::default() }).await {
                peer.send(&answer).await.unwrap();
            }
        }
        session.abort();
        assert_eq!(receiver.end, Some(Ok(())));
        assert_eq!((receiver.digests, receiver.bundles > 0), if ahead { (0, true) } else { (FILES, false) });
        assert_folder(&to, &contents);
        // Each log goes through another process, so there is not one for every step.
        let logs = logs.await.unwrap();
        assert!(logs < 10 + started.elapsed().as_millis() as usize / 200, "{logs} logs");
        std::fs::remove_dir_all(&to).unwrap();
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// After a power failure at the viewer, its part can have the right size and another content.
#[tokio::test]
async fn a_viewer_whose_part_is_something_else_gets_the_whole_file() {
    let _turn = credential_turn();
    let file = std::env::temp_dir().join(format!("rustdesk-part-differs-{}", uuid::Uuid::new_v4()));
    std::fs::write(&file, b"content").unwrap();
    let (conn, mailboxes, mut peer) = file_session(5_000_065).await;
    let session = serve_files(conn, mailboxes);
    peer.send(&fs::new_send(17, JobType::Generic, file.to_string_lossy().into_owned(), 0, true, String::new())).await.unwrap();
    let mut begins_at = None;
    loop {
        match next_file_response(&mut peer).await.expect("the host stands still") {
            file_response::Union::Digest(digest) => {
                let mut action = FileAction::new();
                action.set_send_confirm(FileTransferSendConfirmRequest { id: 17, file_num: digest.file_num,
                    union: Some(file_transfer_send_confirm_request::Union::Resume(FileTransferResume { offset: 3,
                        prefix_sha256: vec![0; 32].into(), ..Default::default() })), ..Default::default() });
                let mut answer = Message::new();
                answer.set_file_action(action);
                peer.send(&answer).await.unwrap();
            }
            file_response::Union::Start(start) => begins_at = Some((start.id, start.file_num, start.offset)),
            file_response::Union::Block(block) => {
                assert_eq!((begins_at, block.data.as_ref()), (Some((17, 0, 0)), b"content".as_ref()));
                break;
            }
            file_response::Union::Error(error) => panic!("{}", error.error),
            _ => {}
        }
    }
    session.abort();
    std::fs::remove_file(&file).unwrap();
}

/// Whether the connection manager hears soon that the line has taken a message of job 17.
async fn is_reported(commands: &mut mpsc::Receiver<ipc::Data>, patience: Duration) -> bool {
    loop {
        match time::timeout(patience, commands.recv()).await {
            Ok(Some(ipc::Data::AuthorizedFS { fs: ipc::FS::ReadTaken { id, generation, .. }, .. })) =>
                return (id, generation) == (17, 4),
            Ok(Some(_)) => {}
            _ => return false,
        }
    }
}

/// On a Windows host the connection manager reads the files, and it cannot see how fast the line is.
#[tokio::test]
async fn the_manager_hears_what_the_line_has_taken() {
    let _turn = credential_turn();
    for (moves, id) in [(false, 5_000_061), (true, 5_000_062)] {
        let (mut conn, mailboxes, mut peer) =
            if moves { moving_file_session(id).await } else { file_session(id).await };
        let mut commands = let_manager_read(&mut conn);
        let (manager, token) = (mailboxes.tx_from_cm_holder.clone(), conn.cm_auth_token.clone());
        let session = serve_files(conn, mailboxes);
        let read = |length| manager.send(ipc::Data::CmFileResponse(ipc::CmFileResponse {
            conn_id: id,
            cm_auth_token: token.clone(),
            response: Box::new(ipc::CmFileResponseKind::ReadBlock {
                id: 17, generation: 4, file_num: 0, data: vec![7; length].into(), compressed: false }),
        })).unwrap();
        // More than the connection may keep pass by, because each one is reported.
        for round in 0..300 {
            read(1024);
            assert!(is_reported(&mut commands, Duration::from_secs(5)).await, "round {round}, moves: {moves}");
            assert!(matches!(next_file_response(&mut peer).await, Some(file_response::Union::Block(_))));
        }
        // The viewer takes nothing any more. The reports end before the connection has too much.
        let mut taken = 0;
        loop {
            read(100_000);
            if !is_reported(&mut commands, Duration::from_millis(500)).await { break; }
            taken += 1;
            assert!(taken < 250, "no brake, moves: {moves}");
        }
        assert!(!session.is_finished(), "moves: {moves}");
        // It goes on when the viewer does.
        for _ in 0..taken {
            assert!(matches!(next_file_response(&mut peer).await, Some(file_response::Union::Block(_))));
        }
        assert!(is_reported(&mut commands, Duration::from_secs(5)).await, "moves: {moves}");
        session.abort();
    }
}

/// After four messages of which it hears nothing, the manager waits, and the download stands still.
#[tokio::test]
async fn the_manager_hears_of_each_kind_of_message() {
    use ipc::CmFileResponseKind::*;
    let piece = ipc::CmFileListPiece { first: 40, size_before: 0, more: false, empty_dirs: Vec::new(), changed_names: None,
        windows_names: None };
    let responses = [
        ReadAhead { id: 17, generation: 4, files: (0..32).map(|file_num| (file_num, 1, 1)).collect() },
        ReadBundle { id: 17, generation: 4, files: vec![0, 1], sizes: vec![1, 1], data: vec![7; 2].into(), compressed: false },
        ReadBlock { id: 17, generation: 4, file_num: 2, data: vec![7; 5].into(), compressed: false },
        ReadError { id: 17, generation: 4, file_num: 3, error: "no".to_owned(), continues: true },
        ReadError { id: 17, generation: 4, file_num: -1, error: "no".to_owned(), continues: true },
        ReadList { id: 17, generation: 4, result: Ok(ipc::CmFileDirectory { id: 17, path: String::new(), entries: Vec::new(),
            piece: Some(piece) }) },
        ReadDigest { id: 17, generation: 4, file_num: 4, last_modified: 1, file_size: 1, is_resume: false },
    ];
    let _turn = credential_turn();
    let (mut conn, mailboxes, mut peer) = file_session(5_000_064).await;
    let mut commands = let_manager_read(&mut conn);
    if let Some(job) = conn.cm_read_jobs.get_mut(&17) {
        job.file_count = Some(40);
        job.list_goes_on = true;
        job.ahead = true;
    }
    let (manager, token) = (mailboxes.tx_from_cm_holder.clone(), conn.cm_auth_token.clone());
    let session = serve_files(conn, mailboxes);
    for response in responses {
        let kind = format!("{response:?}");
        manager.send(ipc::Data::CmFileResponse(ipc::CmFileResponse {
            conn_id: 5_000_064, cm_auth_token: token.clone(), response: Box::new(response) })).unwrap();
        assert!(next_file_response(&mut peer).await.is_some(), "{}", kind);
        assert!(is_reported(&mut commands, Duration::from_secs(5)).await, "{}", kind);
    }
    session.abort();
}

/// What a refused job has on the way would keep the places of the others, and they would stand still.
#[tokio::test]
async fn the_manager_hears_that_a_job_is_refused() {
    use ipc::CmFileResponseKind::*;
    let list = |id| Ok(ipc::CmFileDirectory { id, path: "/".to_owned(), entries: Vec::new(), piece: None });
    let block = |file_num, length| ReadBlock {
        id: 17, generation: 4, file_num, data: vec![7; length].into(), compressed: false };
    for (offset, response) in [
        ReadJobInit { id: 17, generation: 4, result: list(18) },
        ReadList { id: 17, generation: 4, result: list(18) },
        ReadList { id: 17, generation: 4, result: Err("no".to_owned()) },
        block(0, ipc::CM_FILE_BLOCK_MAX_FRAME_BYTES + 1),
        block(1, 5),
        ReadDigest { id: 17, generation: 4, file_num: 1, last_modified: 1, file_size: 1, is_resume: true },
        ReadError { id: 17, generation: 4, file_num: 1, error: "no".to_owned(), continues: true },
    ].into_iter().enumerate() {
        let (mut conn, _mailboxes, mut peer) = file_session(5_000_063 + offset as i32).await;
        let mut commands = let_manager_read(&mut conn);
        if matches!(response, ReadJobInit { .. }) {
            conn.cm_read_jobs.get_mut(&17).unwrap().phase = CmReadPhase::Initializing;
        }
        let name = format!("{response:.60?}");
        let (conn_id, cm_auth_token) = (conn.inner.id(), conn.cm_auth_token.clone());
        conn.handle_cm_file_response(ipc::CmFileResponse { conn_id, cm_auth_token, response: Box::new(response) }).await;
        assert!(conn.cm_read_jobs.is_empty(), "{name}");
        let command = commands.try_recv();
        assert!(matches!(command, Ok(ipc::Data::AuthorizedFS {
            fs: ipc::FS::CancelRead { id: 17, generation: 4, .. }, .. })), "{name}: {}", command.is_ok());
        assert!(matches!(next_file_response(&mut peer).await, Some(file_response::Union::Error(_))), "{name}");
    }
    // A message of a job that has ended is late, and there is nothing to say.
    let (mut conn, _mailboxes, mut peer) = file_session(5_000_079).await;
    let mut commands = let_manager_read(&mut conn);
    conn.cm_read_jobs.clear();
    let (conn_id, cm_auth_token) = (conn.inner.id(), conn.cm_auth_token.clone());
    conn.handle_cm_file_response(ipc::CmFileResponse { conn_id, cm_auth_token, response: Box::new(block(0, 5)) }).await;
    assert!(commands.try_recv().is_err() && next_file_response(&mut peer).await.is_none());
}

/// The manager takes nothing, because its drive is slower than the line. The viewer uploads job 17.
#[tokio::test]
async fn a_manager_that_saves_does_not_hold_up_its_session() {
    const BLOCK: usize = 100_000;
    let _turn = credential_turn();
    let block = |number: i32| {
        let mut data = vec![7; BLOCK];
        data[..4].copy_from_slice(&number.to_le_bytes());
        let mut response = FileResponse::new();
        response.set_block(FileTransferBlock { id: 17, data: data.into(), ..Default::default() });
        let mut message = Message::new();
        message.set_file_response(response);
        message
    };
    // An older viewer does not wait for confirmations. At last such a one is not read any more, but nothing is lost.
    // Files with administrator rights go to a process of their own, whatever the manager does that only shows them.
    for (moves, most, cancels, id, is_administrator) in [(true, 400, true, 5_000_080, false), (false, 120, true, 5_000_081, false),
        (false, 160, false, 5_000_082, false), (true, 400, true, 5_000_083, true)] {
        let (mut conn, mailboxes, mut peer) =
            if moves { moving_file_session(id).await } else { file_session(id).await };
        conn.cm_file_login_published = true;
        conn.cm_write_jobs.insert(17, CmWriteAuthority { generation: 4, phase: CmWritePhase::Active });
        let mut commands = conn.start_cm_ipc_para.take().unwrap().rx_to_cm;
        let mut hanging_manager = None;
        if is_administrator {
            let (files, taken) = mpsc::channel(CM_COMMAND_QUEUE_CAPACITY);
            conn.administrator_files = Some(AdministratorFiles::with_commands(files));
            for _ in 0..CM_COMMAND_QUEUE_CAPACITY { conn.tx_to_cm.try_send(ipc::Data::CmLost).unwrap(); }
            hanging_manager = Some(std::mem::replace(&mut commands, taken));
        }
        let session = serve_files(conn, mailboxes);
        let signals = peer.signals();
        // Longer than a message to the manager may take in other sessions.
        let end = Instant::now() + CM_COMMAND_QUEUE_SEND_TIMEOUT + Duration::from_secs(2);
        let (mut sent, mut probes) = (0, 0);
        loop {
            tokio::select! {
                biased;
                _ = time::sleep_until(end) => break,
                bytes = peer.next() => {
                    let message = Message::parse_from_bytes(&bytes.unwrap().unwrap()).unwrap();
                    if matches!(message.union, Some(message::Union::TestDelay(_))) {
                        probes += 1;
                        peer.send(&message).await.unwrap();
                    }
                }
                _ = signals.room(), if sent < most => {
                    peer.send(&block(sent)).await.unwrap();
                    // An older viewer queues what the line does not take. The queue of this test is small, so it waits for
                    // the line a moment, but not for a host that reads no more. How much a connection holds meanwhile
                    // differs: about 0.3 MB on Windows and 2.7 MB on Linux.
                    if !moves {
                        if let Ok(sent_all) = time::timeout(Duration::from_millis(100), peer.flush_writer()).await {
                            sent_all.unwrap();
                        }
                    }
                    sent += 1;
                }
            }
        }
        assert!(!session.is_finished(), "moves: {moves}");
        // The host hears the answers, although it has more files than it wants.
        assert!(probes >= 5 || !cancels, "{probes} probes, moves: {moves}");
        if moves {
            assert!((80..140).contains(&sent), "{sent} blocks without a brake");
        } else {
            assert_eq!(sent, most);
        }
        if cancels {
            let mut action = FileAction::new();
            action.set_cancel(FileTransferCancel { id: 17, ..Default::default() });
            let mut message = Message::new();
            message.set_file_action(action);
            peer.send(&message).await.unwrap();
            time::sleep(Duration::from_millis(500)).await;
        }
        // Now the manager is ready.
        let mut blocks = 0;
        while blocks < sent {
            let command = time::timeout(Duration::from_secs(5), commands.recv()).await.unwrap().unwrap();
            match command {
                ipc::Data::AuthorizedFS { fs: ipc::FS::WriteBlock { data, .. }, .. } => {
                    assert_eq!(data[..4], i32::to_le_bytes(blocks), "moves: {moves}");
                    blocks += 1;
                }
                ipc::Data::AuthorizedFS { fs: ipc::FS::CancelWrite { id: 17, generation: 4, .. }, .. } => break,
                _ => {}
            }
        }
        if cancels {
            assert!(blocks <= CM_COMMAND_QUEUE_CAPACITY as i32, "{blocks} blocks before the cancellation");
        } else {
            assert_eq!(blocks, sent);
        }
        // The next job gets all the room.
        if moves {
            let room = async { tokio::join!(time::sleep(Duration::from_millis(500)), signals.room()) };
            tokio::select! {
                room = time::timeout(Duration::from_secs(5), room) => { room.expect("no room for the next job"); }
                _ = async { while peer.next().await.is_some() {} } => panic!("the session has ended"),
            }
        }
        assert!(!session.is_finished(), "moves: {moves}");
        session.abort();
        while let Some(Ok(told)) = hanging_manager.as_mut().map(|manager| manager.try_recv()) {
            assert!(matches!(told, ipc::Data::CmLost), "the manager gets {told:?}");
        }
    }
}
