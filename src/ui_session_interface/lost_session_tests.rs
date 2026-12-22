//! A session that was lost with the network, and a computer that can be reached again much later.

use super::*;
use crate::{client::SEC30, viewer_pipeline_smoke_tests::ViewerPipelineUi};
use hbb_common::{
    cpace::run_responder,
    protobuf::Message as _,
    tokio::{
        net::TcpListener,
        time::{sleep, timeout, Duration},
    },
};

const PASSWORD: &str = "lost-session-test";

/// The computer that was away. Returns its connection to a viewer that has logged in and has stayed for a
/// while.
async fn joined_by_a_viewer(address: std::net::SocketAddr) -> Option<Stream> {
    let prs = hbb_common::config::derive_cpace_prs(PASSWORD).unwrap();
    let listener = TcpListener::bind(address).await.unwrap();
    loop {
        let (mut connection, peer) = listener.accept().await.unwrap();
        // The viewer goes on with one of its attempts, and the others end here.
        let Ok(keys) = run_responder(&mut connection, &prs).await else {
            continue;
        };
        let mut stream = Stream::keyed(connection, peer, keys);
        let Some(Ok(login)) = stream.next().await else {
            continue;
        };
        let login = Message::parse_from_bytes(&login).unwrap();
        assert!(matches!(login.union, Some(message::Union::LoginRequest(_))));
        let ends = async { while let Some(Ok(_)) = stream.next().await {} };
        let stays = timeout(Duration::from_secs(3), ends).await.is_err();
        return stays.then_some(stream);
    }
}

#[tokio::test]
async fn a_viewer_stays_with_a_computer_that_was_away_for_long() {
    let address = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap()
    };
    let session = Session::<ViewerPipelineUi>::default();
    let login = session.lc.clone();
    login.write().unwrap().initialize(address.to_string(), ConnType::DEFAULT_CONN, None);
    session.keep_entered_password(PASSWORD.to_owned(), false);
    let (_, lost_round) = session.connection_round_owner.begin().unwrap();
    session.connection_round_owner.finish(lost_round);
    session.go_on_after(lost_round, Some(address), Instant::now());
    // Longer than a viewer waits for the next message.
    sleep(SEC30 + Duration::from_secs(1)).await;
    let joined = timeout(SEC30, joined_by_a_viewer(address)).await;
    let message = session.message_box();
    let viewer = session.clone();
    tokio::task::spawn_blocking(move || viewer.close_and_join()).await.unwrap();
    assert_eq!(message, None);
    assert!(matches!(joined, Ok(Some(_))), "the viewer has not stayed");
}
