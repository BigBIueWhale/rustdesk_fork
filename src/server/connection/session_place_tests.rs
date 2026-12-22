use super::session_place::{
    may_make_way, EARLIER_SESSION, MAX_SESSIONS, MAX_SESSIONS_BESIDE_REMOTE,
    MAX_TUNNEL_CONNECTIONS, MAX_WAITING, NO_PLACE,
};
use super::session_type_tests::{connection, next_message};
use super::*;
use hbb_common::{tcp::FramedStream, tokio_util::sync::CancellationToken};

/// Every test here takes all places.
static ALL_PLACES: Mutex<()> = Mutex::new(());

/// The session with this ID, as `raii::AuthedConnID::published_for_test` registers it.
fn viewer_of(session: i32) -> SessionKey {
    SessionKey {
        peer_id: String::new(),
        name: String::new(),
        session_id: session as u64,
    }
}

fn login_of(session: i32) -> LoginRequest {
    LoginRequest {
        session_id: session as u64,
        ..Default::default()
    }
}

fn wait(places: usize, first_id: i32) -> Vec<SessionPlace> {
    (0..places as i32)
        .map(|offset| SessionPlace::reserve(first_id + offset).unwrap())
        .collect()
}

async fn fill(conn_type: AuthConnType, places: usize, first_id: i32) -> Vec<SessionPlace> {
    let mut held = Vec::new();
    for offset in 0..places as i32 {
        let place = SessionPlace::reserve(first_id + offset).unwrap();
        assert!(place.admits(conn_type, &viewer_of(0)).await);
        held.push(place);
    }
    held
}

#[tokio::test]
async fn a_session_holds_its_place_until_it_ends() {
    let _turn = ALL_PLACES.lock().unwrap();
    let nobody = viewer_of(0);
    let remote = AuthConnType::Remote;
    let mut held = fill(remote, MAX_SESSIONS, 5_500_000).await;
    let mut waiting = wait(MAX_WAITING, 5_500_100);
    assert!(waiting.iter().all(SessionPlace::is_waiting));
    assert!(SessionPlace::reserve(5_500_300).is_none());

    assert!(held[0].admits(remote, &nobody).await);
    assert!(!waiting[0].admits(remote, &nobody).await);
    held.pop();
    assert!(waiting[0].admits(remote, &nobody).await);
    assert!(!waiting[0].is_waiting());
    assert!(!waiting[1].admits(remote, &nobody).await);

    // The end of a waiting connection frees no place.
    waiting.pop();
    assert!(!waiting[1].admits(remote, &nobody).await);
    assert!(SessionPlace::reserve(5_500_300).unwrap().is_waiting());
}

#[tokio::test]
async fn neither_tunnels_nor_other_sessions_keep_remote_control_out() {
    let _turn = ALL_PLACES.lock().unwrap();
    let nobody = viewer_of(0);
    let tunnel = AuthConnType::PortForward;
    let files = AuthConnType::FileTransfer;
    let _tunnels = fill(tunnel, MAX_TUNNEL_CONNECTIONS, 5_505_000).await;
    let _others = fill(files, MAX_SESSIONS_BESIDE_REMOTE, 5_505_300).await;
    let newcomer = SessionPlace::reserve(5_505_400).unwrap();
    for refused in [
        tunnel,
        files,
        AuthConnType::Terminal,
        AuthConnType::ViewCamera,
    ] {
        assert!(!newcomer.admits(refused, &nobody).await, "{refused:?}");
    }
    let kept = MAX_SESSIONS - MAX_SESSIONS_BESIDE_REMOTE;
    let _remotes = fill(AuthConnType::Remote, kept, 5_505_500).await;
    assert!(!newcomer.admits(AuthConnType::Remote, &nobody).await);
}

#[tokio::test]
async fn only_a_silent_session_of_the_same_viewer_is_replaced() {
    let _turn = ALL_PLACES.lock().unwrap();
    let remote = AuthConnType::Remote;
    let _others = fill(remote, MAX_SESSIONS - 1, 5_510_000).await;
    let id = 5_510_100;
    let old_place = fill(remote, 1, id).await;
    let mut old = raii::AuthedConnID::published_for_test(id, AuthConnType::Remote);
    let requests = old.take_end_requests().unwrap();
    let newcomer = SessionPlace::reserve(5_510_101).unwrap();

    assert!(!newcomer.admits(remote, &viewer_of(id)).await, "it answers");
    old.set_silent(true);
    let mut same_computer = viewer_of(id);
    same_computer.session_id += 1;
    for (conn_type, viewer) in [
        (remote, same_computer),
        (remote, viewer_of(0)),
        (AuthConnType::FileTransfer, viewer_of(id)),
    ] {
        assert!(!newcomer.admits(conn_type, &viewer).await);
    }
    old.set_silent(false);
    assert!(!newcomer.admits(remote, &viewer_of(id)).await);
    assert_eq!(*requests.borrow(), None, "nobody has ended it");

    old.set_silent(true);
    let second = SessionPlace::reserve(5_510_102).unwrap();
    let viewer = viewer_of(id);
    let takeover = newcomer.admits(remote, &viewer);
    let end = async {
        time::sleep(Duration::from_millis(50)).await;
        assert_eq!(*requests.borrow(), Some(HostEnd::TakenOver));
        // The place is promised already, and it is not free before the session is gone.
        assert!(!second.admits(remote, &viewer).await);
        assert!(newcomer.is_waiting());
        drop(old);
        drop(old_place);
    };
    assert!(tokio::join!(takeover, end).0);
    assert!(!newcomer.is_waiting());
    assert!(!second.admits(remote, &viewer).await);
}

/// The dead session may hold more than its place.
#[tokio::test]
async fn a_silent_session_is_replaced_even_if_places_are_free() {
    let _turn = ALL_PLACES.lock().unwrap();
    let id = 5_515_000;
    let old_place = fill(AuthConnType::Remote, 1, id).await;
    let mut old = raii::AuthedConnID::published_for_test(id, AuthConnType::Remote);
    let mut requests = old.take_end_requests().unwrap();
    let newcomer = SessionPlace::reserve(5_515_001).unwrap();

    let viewer = viewer_of(id);
    assert!(newcomer.admits(AuthConnType::Remote, &viewer).await);
    assert_eq!(*requests.borrow(), None, "it answers");
    assert!(may_make_way(id, &viewer));
    assert!(!may_make_way(id, &viewer_of(5_515_001)));
    assert!(may_make_way(5_515_002, &viewer), "nobody has that ID");
    old.set_silent(true);
    let end = async {
        requests.changed().await.unwrap();
        assert_eq!(*requests.borrow(), Some(HostEnd::TakenOver));
        drop(old);
        drop(old_place);
    };
    let admitted = newcomer.admits(AuthConnType::Remote, &viewer);
    assert!(tokio::join!(admitted, end).0);
}

/// Nobody waits for a viewer that may never come back while another one is here.
#[tokio::test]
async fn the_session_that_was_silent_for_the_longest_time_gives_way_only_when_it_has_to() {
    let _turn = ALL_PLACES.lock().unwrap();
    let id = 5_516_000;
    let mut others = fill(AuthConnType::Remote, MAX_SESSIONS - 2, 5_516_100).await;
    let _older_place = fill(AuthConnType::Terminal, 1, id).await;
    let mut younger_place = Some(fill(AuthConnType::Remote, 1, id + 1).await);
    let mut older = raii::AuthedConnID::published_for_test(id, AuthConnType::Terminal);
    let mut younger = raii::AuthedConnID::published_for_test(id + 1, AuthConnType::Remote);
    let older_requests = older.take_end_requests().unwrap();
    let mut requests = younger.take_end_requests().unwrap();
    younger.set_silent(true);
    time::sleep(Duration::from_millis(5)).await;
    older.set_silent(true);
    // Another message about the same silence does not make it younger.
    younger.set_silent(true);

    let newcomer = SessionPlace::reserve(5_516_200).unwrap();
    let viewer = viewer_of(5_516_200);
    let end = async {
        requests.changed().await.unwrap();
        assert_eq!(*requests.borrow(), Some(HostEnd::GaveWay));
        drop((younger, younger_place.take()));
    };
    let admitted = newcomer.admits(AuthConnType::Remote, &viewer);
    assert!(tokio::join!(admitted, end).0);
    assert_eq!(*older_requests.borrow(), None);

    others.pop();
    let second = SessionPlace::reserve(5_516_201).unwrap();
    assert!(second.admits(AuthConnType::Remote, &viewer_of(5_516_201)).await);
    assert_eq!(*older_requests.borrow(), None, "there was a place");
    // A tunnel has places of its own, so nobody has to go for it.
    let tunnel = SessionPlace::reserve(5_516_202).unwrap();
    assert!(tunnel.admits(AuthConnType::PortForward, &viewer_of(5_516_202)).await);
    assert_eq!(*older_requests.borrow(), None);
}

/// Answers the host until the connection ends.
async fn answer_probes(mut peer: FramedStream) {
    while let Some(Ok(frame)) = peer.next().await {
        let message = Message::parse_from_bytes(&frame).unwrap();
        if let Some(message::Union::TestDelay(_)) = message.union {
            peer.send(&message).await.unwrap();
        }
    }
}

#[tokio::test]
async fn a_reconnect_replaces_the_dead_session_and_no_live_one() {
    let _turn = ALL_PLACES.lock().unwrap();
    let _others = fill(AuthConnType::Remote, MAX_SESSIONS - 2, 5_520_000).await;
    let addr = SocketAddr::from(([127, 0, 0, 1], 1));
    let (live, dead) = (5_520_100, 5_520_101);
    let mut sessions = Vec::new();
    let mut peers = Vec::new();
    for id in [live, dead] {
        let (mut conn, mailboxes, peer) = connection(id).await;
        conn.lr = login_of(id);
        assert!(conn.settle_session_place().await);
        conn.authorized = true;
        conn.enter_registry(raii::AuthedConnID::published_for_test(
            id,
            AuthConnType::Remote,
        ));
        let session = conn.serve(mailboxes, addr, CancellationToken::new());
        sessions.push(tokio::spawn(session));
        peers.push(peer);
    }
    // The dead peer's socket stays open, as after the loss of its network.
    let _dead_peer = peers.pop().unwrap();
    let live_peer = tokio::spawn(answer_probes(peers.pop().unwrap()));

    let (mut conn, _mailboxes, mut peer) = connection(5_520_102).await;
    conn.lr = login_of(dead);
    assert!(!conn.settle_session_place().await, "it may still answer");
    let refusal = next_message(&mut peer).await.unwrap();
    assert_eq!(refusal.misc().close_reason(), NO_PLACE);
    let for_a_tunnel = next_message(&mut peer).await.unwrap();
    assert_eq!(for_a_tunnel.login_response().error(), NO_PLACE);
    for reason in [NO_PLACE, EARLIER_SESSION] {
        assert!(crate::client::host_reason_passes(reason));
    }

    time::sleep(Duration::from_millis(6_500)).await;
    conn.lr = login_of(live);
    assert!(!conn.settle_session_place().await);
    conn.lr = login_of(dead);
    assert!(conn.settle_session_place().await);
    let dead_session = sessions.pop().unwrap();
    assert!(time::timeout(Duration::from_secs(1), dead_session)
        .await
        .is_ok());
    assert!(!sessions[0].is_finished());
    sessions[0].abort();
    live_peer.abort();
}
