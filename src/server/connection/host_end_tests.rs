use super::host_end::{
    end_other_screen_viewers, HostEnd, HostEndWatch, OWNER_SILENCE_LIMIT, PASSWORD_CHANGED,
    PASSWORD_CHANGED_DURING_LOGIN, PASSWORD_UNCONFIRMED, PRIVACY_MODE_IS_ON, USER_SWITCHED,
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

/// Once a process has a lease, it keeps one. This one outlives every other test.
fn renew_lease() {
    let day = Duration::from_secs(24 * 60 * 60);
    Config::set_runtime_permanent_password_lease_end(std::time::Instant::now() + day);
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
fn the_viewer_reconnects_only_while_its_password_may_be_right() {
    for (reason, reconnects) in [
        (PASSWORD_CHANGED, false),
        (USER_SWITCHED, true),
        (PASSWORD_UNCONFIRMED, true),
    ] {
        for before_first_message in [false, true] {
            assert_eq!(
                crate::client::check_if_retry(
                    "error",
                    "Connection Error",
                    reason,
                    before_first_message,
                ),
                reconnects,
                "{reason}"
            );
        }
    }
}

/// The server of a macOS user keeps running when another user takes the console, and the root
/// service refuses it from then on.
#[tokio::test]
async fn a_user_switch_ends_every_session_at_once() {
    let _turn = CREDENTIAL_TEST.lock().unwrap();
    put_in_force(1);
    renew_lease();
    let (mut viewer, open) = serve(5_300_001, true).await;
    let (mut newcomer, authorizing) = serve(5_300_002, false).await;
    let tunnel = watch();
    assert_eq!(tunnel.due(), None);

    Config::revoke_runtime_permanent_password_lease();
    Config::set_permanent_password_prs_for_runtime("").unwrap();
    assert_eq!(tunnel.due(), Some(HostEnd::UserSwitched));
    let reason = USER_SWITCHED.to_owned();
    assert_eq!(farewell(&mut viewer).await, (reason.clone(), false));
    assert_eq!(farewell(&mut newcomer).await, (reason, true));
    drop((viewer, newcomer));
    assert!(is_over(open).await && is_over(authorizing).await);
    renew_lease();
}

#[tokio::test]
async fn a_silent_owner_ends_the_sessions_after_a_fixed_time() {
    let _turn = CREDENTIAL_TEST.lock().unwrap();
    put_in_force(1);
    renew_lease();
    let session = watch();

    let end = std::time::Instant::now();
    Config::set_runtime_permanent_password_lease_end(end);
    let moment = Duration::from_millis(1);
    assert_eq!(session.due(), None);
    assert_eq!(session.due_at(end + OWNER_SILENCE_LIMIT - moment), None);
    // The server erases the replica that it may not use any more. That does not restart the time.
    Config::set_permanent_password_prs_for_runtime("").unwrap();
    assert_eq!(session.due_at(end + OWNER_SILENCE_LIMIT - moment), None);
    assert_eq!(
        session.due_at(end + OWNER_SILENCE_LIMIT),
        Some(HostEnd::PasswordUnconfirmed)
    );

    // A restarted owner confirms the password, or brings another one.
    put_in_force(1);
    renew_lease();
    assert_eq!(session.due(), None);
    let (mut viewer, open) = serve(5_300_003, true).await;
    Config::set_runtime_permanent_password_lease_end(std::time::Instant::now());
    put_in_force(2);
    assert_eq!(session.due(), None, "not in use before its lease");
    put_in_force(1);
    time::sleep(Duration::from_millis(50)).await;
    assert!(!open.is_finished());

    // The session loop finds the end by itself.
    Config::set_runtime_permanent_password_lease_end(
        std::time::Instant::now() - OWNER_SILENCE_LIMIT + Duration::from_millis(500),
    );
    let reason = (PASSWORD_UNCONFIRMED.to_owned(), false);
    let told = time::timeout(Duration::from_secs(3), async {
        loop {
            // `farewell` would give up before the time is over.
            if let Some(message) = next_message(&mut viewer).await {
                if let Some(message::Union::Misc(misc)) = message.union {
                    if let Some(misc::Union::CloseReason(text)) = misc.union {
                        break (text, false);
                    }
                }
            }
        }
    });
    assert_eq!(told.await.unwrap(), reason);
    drop(viewer);
    assert!(is_over(open).await);

    put_in_force(2);
    renew_lease();
    assert_eq!(session.due(), Some(HostEnd::PasswordChanged));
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
