use super::host_end::{HostEnd, HostEndWatch, PASSWORD_CHANGED};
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
    let (mut conn, mailboxes, peer) = connection(id).await;
    conn.authorized = authorized;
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
    let text = PASSWORD_CHANGED.to_owned();
    assert_eq!(farewell(&mut viewer).await, (text.clone(), false));
    assert_eq!(farewell(&mut newcomer).await, (text, true));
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
    assert_eq!(HostEndWatch::new(stale).due(), Some(HostEnd::PasswordChanged));
}
