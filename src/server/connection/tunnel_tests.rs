//! A tunnel whose program takes nothing for a while, over a real connection: at the computer and at the viewer.
use super::host_end_tests::{put_in_force, renew_lease, CREDENTIAL_TEST};
use super::session_type_tests::{connection_over, keyed_pair, next_message};
use super::*;
use crate::{
    ui_cm_interface::CmEgressSender, ui_session_interface::Session,
    viewer_pipeline_smoke_tests::ViewerPipelineUi,
};
use hbb_common::{
    tcp::{moving::TUNNEL_MESSAGE, FramedStream},
    tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpSocket},
        task::JoinHandle,
    },
    tokio_util::sync::CancellationToken,
};

const SOON: Duration = Duration::from_secs(2);

struct Tunnel {
    /// The program at this end of the tunnel: the service of the computer, or what the owner has started at the viewer.
    program: TcpStream,
    /// The other computer.
    peer: FramedStream,
    /// Only the computer has a connection manager.
    manager: Option<CmEgressSender>,
    cancellation: CancellationToken,
    relay: JoinHandle<ResultType<()>>,
}

impl Tunnel {
    async fn new(at_viewer: bool) -> Self {
        Self::over(at_viewer, keyed_pair(2 * TUNNEL_MESSAGE).await).await
    }

    /// Its session outlives its connection.
    async fn moving(at_viewer: bool) -> Self {
        use crate::common::moving_kind::TUNNEL;
        let (mut viewer, mut host) = keyed_pair(2 * TUNNEL_MESSAGE).await;
        let generation = Config::read_permanent_password_credential_snapshot().generation();
        host.move_as_host(TUNNEL, Config::permanent_password_in_force_at(generation).unwrap()).unwrap();
        viewer.move_as_viewer(TUNNEL).unwrap();
        Self::over(at_viewer, (viewer, host)).await
    }

    async fn over(at_viewer: bool, (viewer, host): (FramedStream, FramedStream)) -> Self {
        // Buffers that hold much less than a message.
        let listener = TcpSocket::new_v4().unwrap();
        listener.set_recv_buffer_size(64 * 1024).unwrap();
        listener.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let listener = listener.listen(1).unwrap();
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_send_buffer_size(4096).unwrap();
        let address = listener.local_addr().unwrap();
        let (socket, program) = tokio::join!(socket.connect(address), listener.accept());
        let socket = Framed::new(socket.unwrap(), BytesCodec::new());

        let cancellation = CancellationToken::new();
        let cancelled = cancellation.clone();
        let (peer, manager, relay) = if at_viewer {
            let relay = tokio::spawn(async move {
                let session = Session::<ViewerPipelineUi>::default();
                crate::port_forward::run_forward(socket, Stream::Tcp(viewer), session, &cancelled).await
            });
            (host, None, relay)
        } else {
            let (mut conn, mailboxes) = connection_over(host, 5_300_001);
            conn.port_forward_socket = Some(socket);
            let ConnectionMailboxes { tx_from_cm_holder, mut rx_from_cm, .. } = mailboxes;
            let relay = tokio::spawn(async move { conn.try_port_forward_loop(&mut rx_from_cm, &cancelled).await });
            (viewer, Some(tx_from_cm_holder), relay)
        };
        Self { program: program.unwrap().0, peer, manager, cancellation, relay }
    }

    /// Sends the program more than it takes, and waits until the relay is busy with that.
    async fn fill(&mut self) -> Vec<u8> {
        let sent: Vec<u8> = (0..TUNNEL_MESSAGE).map(|index| (index % 251) as u8).collect();
        self.peer.send_bytes(sent.clone().into()).await.unwrap();
        self.program.readable().await.unwrap();
        sent
    }

    async fn program_gets(&mut self, expected: &[u8]) {
        let mut received = vec![0; expected.len()];
        time::timeout(SOON, self.program.read_exact(&mut received)).await.unwrap().unwrap();
        assert!(received == expected, "the program got something else");
    }

    async fn peer_gets(&mut self, expected: &[u8]) {
        let mut received = Vec::new();
        while received.len() < expected.len() {
            let part = time::timeout(SOON, self.peer.next()).await.expect("nothing comes").unwrap().unwrap();
            received.extend_from_slice(&part);
        }
        assert!(received == expected, "the peer got something else");
    }

    /// How the relay ends, which it does soon and by itself. Program, peer and manager are still there.
    async fn end(&mut self) -> String {
        match time::timeout(SOON, &mut self.relay).await {
            Ok(Ok(Ok(()))) => "ended".to_owned(),
            Ok(Ok(Err(error))) => error.to_string(),
            Ok(Err(error)) => panic!("{error}"),
            Err(_) => "it goes on".to_owned(),
        }
    }
}

#[tokio::test]
async fn a_program_that_takes_nothing_cannot_keep_its_tunnel_open() {
    for (cause, reason) in [
        ("the server ends", "Server is shutting down"),
        ("the owner closes it", "Close requested from connection manager"),
        ("the manager fails", "test"),
    ] {
        let mut tunnel = Tunnel::new(false).await;
        tunnel.fill().await;
        let manager = tunnel.manager.as_ref().unwrap();
        match cause {
            "the server ends" => tunnel.cancellation.cancel(),
            "the owner closes it" => manager.send(ipc::Data::Close).unwrap(),
            _ => manager.send(ipc::Data::CmErr("test".to_owned())).unwrap(),
        }
        assert_eq!(tunnel.end().await, reason, "{cause}");
    }
    let mut tunnel = Tunnel::new(true).await;
    tunnel.fill().await;
    tunnel.cancellation.cancel();
    assert_eq!(tunnel.end().await, "ended");
}

#[tokio::test]
async fn a_program_that_takes_nothing_can_still_send_and_loses_nothing() {
    for at_viewer in [false, true] {
        let mut tunnel = Tunnel::new(at_viewer).await;
        let sent = tunnel.fill().await;
        if let Some(manager) = &tunnel.manager {
            manager.send(ipc::Data::ChatMessage { text: "not about the tunnel".to_owned() }).unwrap();
        }
        tunnel.peer.send_bytes(b"next request"[..].into()).await.unwrap();
        let answer = [7; 8192];
        tunnel.program.write_all(&answer).await.unwrap();
        tunnel.peer_gets(&answer).await;
        tunnel.program_gets(&sent).await;
        tunnel.program_gets(b"next request").await;
        tunnel.program.write_all(b"next answer").await.unwrap();
        tunnel.peer_gets(b"next answer").await;
        assert!(!tunnel.relay.is_finished());
        tunnel.cancellation.cancel();
        tunnel.end().await;
    }
}

#[tokio::test]
async fn a_program_that_has_said_all_still_gets_what_is_on_its_way() {
    for (at_viewer, reason) in [(false, "Forward reset by the peer"), (true, "ended")] {
        let mut tunnel = Tunnel::new(at_viewer).await;
        let sent = tunnel.fill().await;
        tunnel.program.shutdown().await.unwrap();
        time::sleep(Duration::from_millis(100)).await;
        assert!(!tunnel.relay.is_finished());
        tunnel.program_gets(&sent).await;
        assert_eq!(tunnel.end().await, reason);
    }
}

/// The login of a tunnel is answered at a place of its own, and that had not begun the session that moves.
#[tokio::test]
async fn a_tunnel_begins_a_session_that_outlives_its_connection() {
    let _turn = CREDENTIAL_TEST.lock().unwrap_or_else(|error| error.into_inner());
    put_in_force(0x71);
    renew_lease();
    let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
    // A viewer from before sessions could move does not ask for it.
    for (id, can_move) in [(5_300_002, true), (5_300_003, false)] {
        let (mut viewer, host) = keyed_pair(2 * TUNNEL_MESSAGE).await;
        let (mut conn, _mailboxes) = connection_over(host, id);
        conn.lr.can_move = can_move;
        conn.lr.set_port_forward(PortForward {
            host: "127.0.0.1".to_owned(),
            port: service.local_addr().unwrap().port().into(),
            ..Default::default()
        });
        assert!(conn.send_logon_response_and_keep_alive().await.is_some());
        let answer = next_message(&mut viewer).await.expect("an answer");
        assert!(answer.login_response().has_peer_info());
        assert_eq!(answer.login_response().can_move, can_move);
        assert_eq!(conn.stream.can_move(), can_move);
    }
}

/// A program sends its last megabytes and closes, while the network takes them slowly. This took two seconds at most, and
/// then the rest was lost without a word.
#[tokio::test]
async fn what_a_program_has_sent_arrives_although_it_has_closed() {
    let _turn = CREDENTIAL_TEST.lock().unwrap_or_else(|error| error.into_inner());
    put_in_force(0x72);
    renew_lease();
    for at_viewer in [false, true] {
        let mut tunnel = Tunnel::moving(at_viewer).await;
        // More than the kernel keeps, and less than the session does.
        let sent: Vec<u8> = (0..7 * TUNNEL_MESSAGE).map(|index| (index % 251) as u8).collect();
        time::timeout(SOON, tunnel.program.write_all(&sent)).await.unwrap().unwrap();
        tunnel.program.shutdown().await.unwrap();
        time::sleep(Duration::from_millis(2500)).await;
        if tunnel.relay.is_finished() {
            panic!("at the viewer: {at_viewer}, and the peer has not taken it yet: {}", tunnel.end().await);
        }
        tunnel.peer_gets(&sent).await;
        assert!(time::timeout(SOON, tunnel.peer.next()).await.unwrap().is_none(), "and then the end");
        tunnel.peer.flush_writer().await.unwrap();
        assert_ne!(tunnel.end().await, "it goes on");
    }
}

/// It could take a cut transfer for a whole one.
#[tokio::test]
async fn a_program_gets_a_reset_unless_the_other_end_has_said_that_this_was_all() {
    let _turn = CREDENTIAL_TEST.lock().unwrap_or_else(|error| error.into_inner());
    put_in_force(0x73);
    renew_lease();
    for at_viewer in [false, true] {
        for is_whole in [false, true] {
            let mut tunnel = Tunnel::moving(at_viewer).await;
            tunnel.peer.send_bytes(b"part"[..].into()).await.unwrap();
            tunnel.program_gets(b"part").await;
            if is_whole {
                tunnel.peer.flush_writer().await.unwrap();
            } else {
                tunnel.cancellation.cancel();
            }
            let end = time::timeout(SOON, tunnel.program.read(&mut [0; 8])).await.expect("an end");
            let is_reset = matches!(&end, Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset);
            assert!(is_reset != is_whole && (is_reset || matches!(end, Ok(0))), "{at_viewer} {is_whole}: {end:?}");
        }
    }
}
