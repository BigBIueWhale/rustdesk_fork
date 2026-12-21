//! R-P14b / R-T1(b): an unauthenticated peer can produce a valid step ① without knowing the
//! password. The responder must then end the handshake at its absolute deadline, however the peer
//! divides its waiting between the steps, and must not charge the wait as a password guess. The
//! viewer must not mistake that deadline, or a silent path, for a rejected password.

use hbb_common::{
    bytes::Bytes,
    cpace::{
        guess_limiter_allows, record_handshake_failure, run_initiator, run_responder,
        HandshakeError, RESPONDER_HANDSHAKE_TIMEOUT_MS,
    },
    message_proto::{cpace::Union, Cpace, CpaceStep1},
    tcp::FramedStream,
};
use std::{
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    time::Instant,
};

async fn withhold_step3(before_step1: Duration) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
    let mut client = FramedStream::from(client.unwrap(), addr);
    let (server, peer) = accepted.unwrap();

    let started = Instant::now();
    let responder = tokio::spawn(async move {
        let mut stream = FramedStream::from(server, peer);
        let result = run_responder(&mut stream, "deadline-password").await;
        (result.map(|_| ()), stream.is_secured(), started.elapsed())
    });

    tokio::time::sleep(before_step1).await;
    client
        .send(&Cpace {
            union: Some(Union::Step1(CpaceStep1 {
                sid_a: Bytes::from_static(&[7; 16]),
                ad_a: Bytes::from_static(b"viewer"),
                ..Default::default()
            })),
            ..Default::default()
        })
        .await
        .unwrap();
    let step2 = client.next().await.unwrap().unwrap();
    assert!(!step2.is_empty(), "step ① was accepted without a password");

    let (result, secured, elapsed) = responder.await.unwrap();
    assert_eq!(result, Err(HandshakeError::Io));
    assert!(!secured);
    let deadline = Duration::from_millis(RESPONDER_HANDSHAKE_TIMEOUT_MS);
    assert!(
        elapsed >= deadline && elapsed < deadline + Duration::from_secs(1),
        "the handshake ended after {elapsed:?}"
    );
}

#[tokio::test]
async fn withheld_step3_ends_at_the_whole_handshake_deadline() {
    tokio::join!(
        withhold_step3(Duration::ZERO),
        withhold_step3(Duration::from_secs(4)),
    );

    let source = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9));
    for _ in 0..32 {
        assert!(!record_handshake_failure(source, HandshakeError::Io));
    }
    assert!(guess_limiter_allows(source));
}

/// Relay a real handshake up to step ③, withhold that step from the responder, and close the
/// viewer's connection `close_after` its start, or never.
async fn viewer_outcome_without_step4(
    step2_delay: Duration,
    close_after: Option<Duration>,
) -> HandshakeError {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
    let mut viewer = FramedStream::from(client.unwrap(), addr);
    let mut to_viewer = FramedStream::from(accepted.unwrap().0, addr);
    let (client, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
    let mut to_responder = FramedStream::from(client.unwrap(), addr);
    let mut server = FramedStream::from(accepted.unwrap().0, addr);

    let started = Instant::now();
    let responder = tokio::spawn(async move { run_responder(&mut server, "password").await });
    let viewer = tokio::spawn(async move { run_initiator(&mut viewer, "password").await });

    let step1 = to_viewer.next().await.unwrap().unwrap();
    to_responder.send_raw(step1.to_vec()).await.unwrap();
    let step2 = to_responder.next().await.unwrap().unwrap();
    tokio::time::sleep(step2_delay).await;
    to_viewer.send_raw(step2.to_vec()).await.unwrap();
    to_viewer.next().await.unwrap().unwrap(); // step ③
    if let Some(close_after) = close_after {
        tokio::time::sleep_until(started + close_after).await;
        drop(to_viewer);
    }

    let outcome = viewer.await.unwrap();
    responder.abort();
    outcome.err().expect("no step ④ was sent")
}

#[tokio::test]
async fn only_a_prompt_close_after_step3_suggests_a_rejected_password() {
    let deadline = Duration::from_millis(RESPONDER_HANDSHAKE_TIMEOUT_MS);
    let slow = Duration::from_secs(3);
    let (rejected, deadline_closed, silent) = tokio::join!(
        viewer_outcome_without_step4(Duration::ZERO, Some(Duration::from_millis(200))),
        viewer_outcome_without_step4(slow, Some(deadline + Duration::from_millis(500))),
        viewer_outcome_without_step4(Duration::ZERO, None),
    );
    assert_eq!(rejected, HandshakeError::PeerConfirmationUnavailable);
    assert_eq!(deadline_closed, HandshakeError::Io);
    assert_eq!(silent, HandshakeError::Io);
}
