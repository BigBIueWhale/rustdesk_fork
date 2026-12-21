use super::host_end::{
    end_other_screen_viewers, HostEnd, HostEndWatch, PASSWORD_CHANGED,
    PASSWORD_CHANGED_DURING_LOGIN, PRIVACY_MODE_IS_ON,
};
use super::session_type_tests::{connection, next_message};
use super::*;
use crate::server::{
    quiesce_windows_credential_authentication, resume_windows_credential_authentication,
};
use hbb_common::{
    sodiumoxide::base64,
    tcp::FramedStream,
    tokio::{net::TcpListener, task::JoinHandle},
    tokio_util::sync::CancellationToken,
};

/// Every test here replaces the credential of the process.
static CREDENTIAL_TEST: Mutex<()> = Mutex::new(());

fn put_in_force(password: u8) {
    let prs = base64::encode([password; 32], base64::Variant::Original);
    Config::set_permanent_password_prs_for_runtime(&prs).unwrap();
}

fn watch() -> HostEndWatch {
    HostEndWatch::new(Config::read_permanent_password_credential_snapshot().generation())
}

async fn serve(id: i32, authorized: bool) -> (FramedStream, JoinHandle<()>) {
    serve_as(id, authorized, None).await
}

async fn serve_as(
    id: i32,
    authorized: bool,
    conn_type: Option<AuthConnType>,
) -> (FramedStream, JoinHandle<()>) {
    let (mut conn, mailboxes, peer) = connection(id).await;
    conn.authorized = authorized;
    if let Some(conn_type) = conn_type {
        conn.enter_registry(raii::AuthedConnID::published_for_test(id, conn_type));
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], 1));
    let session = tokio::spawn(conn.serve(mailboxes, addr, true, CancellationToken::new()));
    (peer, session)
}

/// The text with which the host ends the session, and whether it is a login error.
async fn farewell(peer: &mut FramedStream) -> (String, bool) {
    loop {
        match next_message(peer).await.expect("the host says why").union {
            Some(message::Union::Misc(misc)) => {
                if let Some(misc::Union::CloseReason(reason)) = misc.union {
                    return (reason, false);
                }
            }
            Some(message::Union::LoginResponse(response)) => {
                return (response.error().to_owned(), true)
            }
            _ => {}
        }
    }
}

async fn is_over(session: JoinHandle<()>) -> bool {
    time::timeout(Duration::from_secs(3), session)
        .await
        .is_ok_and(|ended| ended.is_ok())
}

#[tokio::test]
async fn a_new_password_ends_exactly_the_sessions_of_the_former_one() {
    let _turn = CREDENTIAL_TEST.lock().unwrap();
    put_in_force(1);
    let (mut viewer, old) = serve(5_100_001, true).await;
    let (mut newcomer, authorizing) = serve(5_100_002, false).await;

    put_in_force(1);
    time::sleep(Duration::from_millis(50)).await;
    assert!(!old.is_finished() && !authorizing.is_finished());

    put_in_force(2);
    let (_current_viewer, current) = serve(5_100_003, true).await;
    let ended = (PASSWORD_CHANGED.to_owned(), false);
    let refused = (PASSWORD_CHANGED_DURING_LOGIN.to_owned(), true);
    assert_eq!(farewell(&mut viewer).await, ended);
    assert_eq!(farewell(&mut newcomer).await, refused);
    drop((viewer, newcomer));
    assert!(is_over(old).await && is_over(authorizing).await);
    assert!(!current.is_finished());
    current.abort();
}

#[test]
fn the_viewer_does_not_reconnect_with_the_former_password() {
    for before_first_message in [false, true] {
        assert!(!crate::client::check_if_retry(
            "error",
            "Connection Error",
            PASSWORD_CHANGED,
            before_first_message,
        ));
    }
}

#[tokio::test]
async fn a_peer_that_does_not_leave_cannot_keep_the_session() {
    let _turn = CREDENTIAL_TEST.lock().unwrap();
    put_in_force(1);
    let (_silent_peer, session) = serve(5_100_004, true).await;
    put_in_force(2);
    assert!(is_over(session).await);
}

#[tokio::test]
async fn a_new_password_ends_a_tunnel_before_and_during_its_relay() {
    let _turn = CREDENTIAL_TEST.lock().unwrap();
    for replaced_before_the_relay in [true, false] {
        put_in_force(1);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = TcpStream::connect(listener.local_addr().unwrap());
        let (target, service) = tokio::join!(target, listener.accept());
        let _service = service.unwrap();
        let (mut conn, mut mailboxes, _peer) = connection(5_100_005).await;
        conn.authorized = true;
        conn.port_forward_socket = Some(Framed::new(target.unwrap(), BytesCodec::new()));
        if replaced_before_the_relay {
            put_in_force(2);
        }
        let cancellation = CancellationToken::new();
        let relay = conn.try_port_forward_loop(&mut mailboxes.rx_from_cm, &cancellation);
        let replace = async {
            time::sleep(Duration::from_millis(50)).await;
            put_in_force(2);
        };
        let (ended, ()) = tokio::join!(time::timeout(Duration::from_secs(2), relay), replace);
        assert!(ended.unwrap().is_err());
    }
}

/// Windows empties the replica of the service's credential while it stores a change.
#[test]
fn a_change_that_is_not_stored_ends_nothing_and_a_removed_password_ends_the_session() {
    let _turn = CREDENTIAL_TEST.lock().unwrap();
    put_in_force(1);
    let session = watch();
    let quiesce = || quiesce_windows_credential_authentication().unwrap();

    quiesce();
    assert_eq!(session.due(), None);
    put_in_force(1);
    resume_windows_credential_authentication();
    assert_eq!(session.due(), None);

    quiesce();
    Config::set_permanent_password_prs_for_runtime("").unwrap();
    resume_windows_credential_authentication();
    assert_eq!(session.due(), Some(HostEnd::PasswordChanged));

    // The generation that keyed this connection is gone before the connection exists.
    put_in_force(1);
    let stale = Config::read_permanent_password_credential_snapshot().generation();
    put_in_force(2);
    assert_eq!(
        HostEndWatch::new(stale).due(),
        Some(HostEnd::PasswordChanged)
    );
}

#[tokio::test]
async fn privacy_mode_ends_every_other_session_that_sees_the_screen() {
    let _turn = CREDENTIAL_TEST.lock().unwrap();
    put_in_force(1);
    let (_owner_peer, owner) = serve_as(5_200_001, true, Some(AuthConnType::Remote)).await;
    let (mut watching_peer, watching) = serve_as(5_200_002, true, Some(AuthConnType::Remote)).await;
    // Admitted, and so in the registry, but not authorized yet.
    let (mut new_peer, logging_in) = serve_as(5_200_003, false, Some(AuthConnType::Remote)).await;
    let mut others = Vec::new();
    for (id, conn_type) in [
        (5_200_004, AuthConnType::ViewCamera),
        (5_200_005, AuthConnType::FileTransfer),
        (5_200_006, AuthConnType::Terminal),
        (5_200_007, AuthConnType::PortForward),
    ] {
        others.push(serve_as(id, true, Some(conn_type)).await);
    }

    // None of the peers reads or closes anything meanwhile.
    assert!(end_other_screen_viewers(5_200_001).await);
    let notice = loop {
        match next_message(&mut watching_peer)
            .await
            .expect("the host says why")
            .union
        {
            Some(message::Union::Misc(misc)) if misc.has_back_notification() => break misc,
            _ => {}
        }
    };
    assert_eq!(
        notice.back_notification().privacy_mode_state(),
        back_notification::PrivacyModeState::PrvOnByOther
    );
    let refusal = (PRIVACY_MODE_IS_ON.to_owned(), true);
    assert_eq!(farewell(&mut new_peer).await, refusal);
    assert!(is_over(watching).await && is_over(logging_in).await);
    assert!(!owner.is_finished());
    owner.abort();
    for (_peer, session) in others {
        assert!(!session.is_finished());
        session.abort();
    }
}

#[tokio::test]
async fn nothing_is_sent_to_a_session_that_has_to_end() {
    let _turn = CREDENTIAL_TEST.lock().unwrap();
    put_in_force(1);
    let id = 5_200_010;
    let (mut conn, mailboxes, mut peer) = connection(id).await;
    conn.authorized = true;
    conn.enter_registry(raii::AuthedConnID::published_for_test(
        id,
        AuthConnType::Remote,
    ));
    // What was queued before privacy mode was reported must not be sent after it.
    let mut screenshot = Message::new();
    screenshot.set_screenshot_response(ScreenshotResponse::new());
    conn.inner.send(Arc::new(screenshot));
    let mut frame = Message::new();
    frame.set_video_frame(VideoFrame {
        generation: 1,
        union: Some(video_frame::Union::Vp9s(EncodedVideoFrames {
            frames: vec![EncodedVideoFrame {
                key: true,
                data: vec![1].into(),
                ..Default::default()
            }],
            ..Default::default()
        })),
        ..Default::default()
    });
    conn.inner
        .send_video_frame(Arc::new(frame), VideoSource::Monitor, 0, 1);
    let ending = tokio::spawn(end_other_screen_viewers(0));
    tokio::task::yield_now().await;

    let addr = SocketAddr::from(([127, 0, 0, 1], 1));
    let session = tokio::spawn(conn.serve(mailboxes, addr, true, CancellationToken::new()));
    let only = next_message(&mut peer).await.unwrap();
    assert!(only.misc().has_back_notification());
    assert!(next_message(&mut peer).await.is_none());
    assert!(ending.await.unwrap());
    drop(peer);
    assert!(is_over(session).await);
}
