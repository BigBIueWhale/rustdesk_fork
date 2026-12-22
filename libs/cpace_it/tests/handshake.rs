//! Wire-level integration tests for the CPace choke-point handshake (R-P14):
//! a `FramedStream` and a bare socket over loopback TCP (127.0.0.1 only — never
//! 0.0.0.0) drive [`run_initiator`]/[`run_responder`] to completion, then the
//! two-key [`DirectionalCipher`] is exercised in both directions. Adversarial
//! cases cover the wrong-password (R-P3/R-P14c) and out-of-order (R-P14a) aborts.

use hbb_common::bytes::{Bytes, BytesMut};
use hbb_common::cpace::{
    answer_greeting, receive_greeting, run_initiator, run_initiator_with_ticket, run_responder,
    send_refusal,
    DirectionalCipher, DirectionalKeys, HandshakeError, Ticket,
};
use hbb_common::futures::task::AtomicWaker;
use hbb_common::message_proto::{cpace::Union as CpaceUnion, Cpace, CpaceStep1, CpaceStep3};
use hbb_common::protobuf::Message as _;
use hbb_common::tcp::FramedStream;
use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

struct ReadControl {
    remaining: AtomicUsize,
    received: AtomicUsize,
    progress: Notify,
    waker: AtomicWaker,
}

impl ReadControl {
    fn set_budget(&self, bytes: usize) {
        self.remaining.store(bytes, Ordering::Release);
        self.waker.wake();
    }

    async fn reached(&self, bytes: usize) {
        loop {
            let progress = self.progress.notified();
            if self.received.load(Ordering::Acquire) >= bytes {
                return;
            }
            progress.await;
        }
    }
}

struct ObservedTcp {
    socket: TcpStream,
    control: Arc<ReadControl>,
}

impl AsyncRead for ObservedTcp {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if output.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        this.control.waker.register(cx.waker());
        let remaining = this.control.remaining.load(Ordering::Acquire);
        if remaining == 0 {
            return Poll::Pending;
        }
        let mut bytes = [0; 256];
        let length = remaining.min(output.remaining()).min(bytes.len());
        let mut input = ReadBuf::new(&mut bytes[..length]);
        match Pin::new(&mut this.socket).poll_read(cx, &mut input) {
            Poll::Ready(Ok(())) => {
                let received = input.filled();
                output.put_slice(received);
                if remaining != usize::MAX {
                    this.control
                        .remaining
                        .fetch_sub(received.len(), Ordering::AcqRel);
                    this.control
                        .received
                        .fetch_add(received.len(), Ordering::Release);
                    this.control.progress.notify_one();
                }
                Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}

impl AsyncWrite for ObservedTcp {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().socket).poll_write(cx, bytes)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().socket).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().socket).poll_shutdown(cx)
    }
}

/// Extract the error without requiring the `Ok` type to be `Debug` (the
/// handshake's success type, `DirectionalKeys`, deliberately is not — it carries
/// secret keys, so `unwrap_err` is unavailable).
fn err_of<T>(r: Result<T, HandshakeError>) -> HandshakeError {
    match r {
        Ok(_) => panic!("expected a handshake error, got Ok"),
        Err(e) => e,
    }
}

/// Connected loopback TCP sockets (127.0.0.1, ephemeral port).
async fn loopback_sockets() -> (TcpStream, TcpStream, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
    let client = client.unwrap();
    let (server, _) = accepted.unwrap();
    (client, server, addr)
}

async fn loopback_pair() -> (FramedStream, FramedStream) {
    let (client, server, addr) = loopback_sockets().await;
    (
        FramedStream::from(client, addr),
        FramedStream::from(server, addr),
    )
}

/// A viewer's stream and the bare socket of a responder.
async fn viewer_and_responder() -> (FramedStream, TcpStream) {
    let (client, server, addr) = loopback_sockets().await;
    (FramedStream::from(client, addr), server)
}

fn keyed(server: TcpStream, keys: DirectionalKeys) -> FramedStream {
    let addr = server.local_addr().unwrap();
    FramedStream::keyed(server, addr, keys)
}

#[tokio::test]
async fn handshake_round_trip_and_two_key_cipher() {
    let (mut si, mut sr) = viewer_and_responder().await;
    let pw = "correct horse battery staple";
    let (ri, rr) = tokio::join!(run_initiator(&mut si, pw), run_responder(&mut sr, pw));
    let ki = ri.expect("initiator derives keys");
    let kr = rr.expect("responder derives keys");

    // Mirrored slots (R-P2): initiator.send == responder.recv, and vice versa.
    assert_eq!(ki.send, kr.recv);
    assert_eq!(ki.recv, kr.send);
    // Per-direction keys actually differ (R-P10) — single-key reuse is impossible.
    assert_ne!(ki.send, ki.recv);

    // The two-key cipher round-trips in both directions.
    let mut ci = DirectionalCipher::new(&ki);
    let mut cr = DirectionalCipher::new(&kr);
    let mut ct = BytesMut::from(ci.seal(b"hello from the viewer").unwrap().as_slice());
    cr.open(&mut ct).unwrap();
    assert_eq!(&ct[..], b"hello from the viewer");
    let mut ct2 = BytesMut::from(cr.seal(b"hello from the controlled host").unwrap().as_slice());
    ci.open(&mut ct2).unwrap();
    assert_eq!(&ct2[..], b"hello from the controlled host");

    // R-P10: a frame sealed under the send key must NOT open under the same side's
    // recv key. Collapsing to one key (the inherited bug) would make this succeed.
    let mut sealer = DirectionalCipher::new(&ki); // seals under ki.send
    let mut outbound = BytesMut::from(sealer.seal(b"probe").unwrap().as_slice());
    let mut self_recv = DirectionalCipher::new(&ki); // opens under ki.recv
    assert!(self_recv.open(&mut outbound).is_err());
}

/// R-P10 / R-A5 / §20 transport security: the per-direction nonce IS the receiver's MONOTONIC read_seq
/// (DirectionalCipher::open advances it before authentication), NOT a frame-embedded seq.
/// So a REPLAYED frame (re-sent) and a REORDERED frame (opened at the wrong position) both present a
/// different nonce than they were sealed under and FAIL the AEAD — the inherited replay/reorder hole is
/// closed by construction. A regression to a frame-carried seq, or a read_seq reset, would silently
/// re-open it; the round-trip / FIFO tests above only ever exercise the IN-ORDER happy path, so this is
/// the only guard on the replay/reorder property. ([[s20-transport-infiltration-audited]] read-verified
/// it; this gates it.)
#[tokio::test]
async fn directional_cipher_rejects_replay_and_reorder() {
    let (mut si, mut sr) = viewer_and_responder().await;
    let pw = "replay-reorder-test";
    let (ri, rr) = tokio::join!(run_initiator(&mut si, pw), run_responder(&mut sr, pw));
    let ki = ri.expect("initiator keys");
    let kr = rr.expect("responder keys");

    // Two frames sealed IN ORDER under ki.send (seq 1, then seq 2); the receiver opens under
    // kr.recv == ki.send (mirrored, R-P2).
    let mut sender = DirectionalCipher::new(&ki);
    let c0 = sender.seal(b"frame zero").unwrap(); // nonce(1)
    let c1 = sender.seal(b"frame one").unwrap(); // nonce(2)

    // REPLAY: a fresh receiver opens c0 (read_seq->1, nonce(1) == c0's: ok), then re-opens the SAME c0 —
    // the second open is at read_seq->2's nonce(2), not c0's nonce(1), so the AEAD rejects it.
    let mut rx_replay = DirectionalCipher::new(&kr);
    let mut plaintext = BytesMut::from(c0.as_slice());
    rx_replay.open(&mut plaintext).unwrap();
    assert_eq!(&plaintext[..], b"frame zero");
    let mut replay = BytesMut::from(c0.as_slice());
    assert!(
        rx_replay.open(&mut replay).is_err(),
        "a replayed frame MUST be rejected (the monotonic nonce moved on)"
    );

    // REORDER: a fresh receiver opens c1 FIRST — c1 was sealed at seq 2 but is opened at read_seq->1's
    // nonce(1), so the AEAD rejects the out-of-order frame.
    let mut rx_reorder = DirectionalCipher::new(&kr);
    let mut reordered = BytesMut::from(c1.as_slice());
    assert!(
        rx_reorder.open(&mut reordered).is_err(),
        "an out-of-order frame MUST be rejected (sealed at seq 2, opened at the seq-1 nonce)"
    );
}

#[tokio::test]
async fn matching_password_streams_can_exchange_after_keying() {
    let (mut si, mut sr) = viewer_and_responder().await;
    let pw = "s3cret-äöü"; // non-ASCII PRS exercises the NFC path (R-A10)
    let (ri, rr) = tokio::join!(run_initiator(&mut si, pw), run_responder(&mut sr, pw));
    let mut ci = DirectionalCipher::new(&ri.expect("initiator keys"));
    let mut cr = DirectionalCipher::new(&rr.expect("responder keys"));
    // Several frames each direction: nonces advance independently, no reuse.
    for i in 0..4u8 {
        let msg = vec![i; 100];
        let mut frame = BytesMut::from(ci.seal(&msg).unwrap().as_slice());
        cr.open(&mut frame).unwrap();
        assert_eq!(&frame[..], msg);
        let reply = vec![i.wrapping_add(1); 64];
        let mut frame = BytesMut::from(cr.seal(&reply).unwrap().as_slice());
        ci.open(&mut frame).unwrap();
        assert_eq!(&frame[..], reply);
    }
}

#[tokio::test]
async fn framed_stream_encrypts_after_session_keys_installed() {
    let (mut si, mut sr) = viewer_and_responder().await;
    let pw = "stream-key-test";
    let (ri, rr) = tokio::join!(run_initiator(&mut si, pw), run_responder(&mut sr, pw));
    // Engage the two-key cipher on each FramedStream — the choke-point keying call
    // that the cutover will make after a confirmed handshake.
    si.set_session_keys(ri.expect("initiator keys"));
    let mut sr = keyed(sr, rr.expect("responder keys"));
    assert!(si.is_secured() && sr.is_secured());

    // An application frame now travels encrypted and decrypts on the peer, in both
    // directions (each uses the mirrored per-direction key, R-P2/R-P10).
    si.send_raw(b"keyed application payload".to_vec()).await.unwrap();
    let got = sr.next().await.unwrap().unwrap();
    assert_eq!(&got[..], b"keyed application payload");
    sr.send_raw(b"reply from the controlled host".to_vec()).await.unwrap();
    let got2 = si.next().await.unwrap().unwrap();
    assert_eq!(&got2[..], b"reply from the controlled host");
}

#[tokio::test]
async fn responder_many_frames_decrypt_in_strict_fifo_order() {
    // R-T8 / R-P2 / R-P10 — and the regression harness the §20 R-T3 writer-task refactor MUST keep
    // green: on the keyed responder->initiator stream every frame is sealed with k_s2c, advancing
    // write_seq by one; the initiator opens with k_s2c, advancing read_seq. Send N distinct frames
    // back-to-back and assert each arrives in the EXACT order sent and decrypts. A nonce-sequencing
    // regression — or a future writer-task that reorders, drops, or double-seals a frame — desyncs
    // write_seq/read_seq and fails the AEAD here.
    let (mut si, mut sr) = viewer_and_responder().await;
    let pw = "fifo-order-pw";
    let (ri, rr) = tokio::join!(run_initiator(&mut si, pw), run_responder(&mut sr, pw));
    si.set_session_keys(ri.expect("initiator keys"));
    let mut sr = keyed(sr, rr.expect("responder keys"));
    const N: usize = 100; // ~3 KB framed: fits the loopback socket buffer, so no reader is needed mid-send
    for i in 0..N {
        sr.send_raw(format!("frame-{i:05}").into_bytes()).await.unwrap();
    }
    for i in 0..N {
        let got = si.next().await.expect("frame present").expect("frame decrypts");
        assert_eq!(
            &got[..],
            format!("frame-{i:05}").as_bytes(),
            "frame {i} arrived out of order or corrupt — a write_seq/read_seq desync"
        );
    }
}

/// R-T5: cancel actually polled reads after real TCP bytes enter the persistent frame owner.
/// A two-byte header is read in two stages, followed by part of the ciphertext. No complete
/// frame or nonce may be consumed before cancellation; later reads must authenticate both frames.
#[tokio::test]
async fn r_t5_dropped_next_does_not_advance_read_seq() {
    let (client, server, addr) = loopback_sockets().await;
    let control = Arc::new(ReadControl {
        remaining: AtomicUsize::new(usize::MAX),
        received: AtomicUsize::new(0),
        progress: Notify::new(),
        waker: AtomicWaker::new(),
    });
    let mut si = FramedStream::from(client, addr);
    let mut sr = ObservedTcp {
        socket: server,
        control: Arc::clone(&control),
    };
    let pw = "cancel-safety-test";
    let (ri, rr) = tokio::join!(run_initiator(&mut si, pw), run_responder(&mut sr, pw));
    si.set_session_keys(ri.expect("initiator keys"));
    let mut sr = FramedStream::keyed(sr, addr, rr.expect("responder keys"));

    let payload = vec![0x7a; 128];
    si.send_raw(payload.clone()).await.unwrap();
    si.flush_writer().await.unwrap();
    let budgets = [1, 1, 7];
    let mut received = 0;
    for budget in budgets {
        control.set_budget(budget);
        received += budget;
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            tokio::select! {
                biased;
                result = sr.next() => panic!("a partial frame became ready: {:?}", result),
                _ = control.reached(received) => {},
            }
        })
        .await
        .expect("the pending read must consume its exact native TCP byte budget");
        assert_eq!(control.received.load(Ordering::Acquire), received);
        assert_eq!(control.remaining.load(Ordering::Acquire), 0);
        assert_eq!(
            sr.recv_counter(),
            0,
            "partial reads must not advance the nonce"
        );
    }

    control.set_budget(usize::MAX);
    let got = tokio::time::timeout(std::time::Duration::from_secs(1), sr.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(&got[..], payload.as_slice());
    assert_eq!(sr.recv_counter(), 1);
    si.send_raw(b"next-nonce".to_vec()).await.unwrap();
    let got = tokio::time::timeout(std::time::Duration::from_secs(1), sr.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(&got[..], b"next-nonce");
    assert_eq!(sr.recv_counter(), 2);
    println!(
        "CPACE_PENDING_READ_CANCEL=pass stages={} partial_socket_bytes={} recv_counter={}",
        budgets.len(), received, sr.recv_counter()
    );
}

/// R-S7: the handshake caps frames at 4 KiB pre-PAKE (the only attacker-reachable
/// parser before keying), then RAISES the cap to the session ceiling on success.
/// A 100 KiB frame — far over the pre-auth cap — therefore flows only because
/// keying raised it; if the reset were missing the receiver's decode would reject
/// it as "Too big packet". This pins the post-key half of the frame-cap control.
#[tokio::test]
async fn r_s7_large_frame_flows_only_after_keying_raises_the_cap() {
    let (mut si, mut sr) = viewer_and_responder().await;
    let pw = "frame-cap-test";
    let (ri, rr) = tokio::join!(run_initiator(&mut si, pw), run_responder(&mut sr, pw));
    si.set_session_keys(ri.expect("initiator keys"));
    let mut sr = keyed(sr, rr.expect("responder keys"));

    let big = vec![0xABu8; 100 * 1024]; // 100 KiB ≫ the 4 KiB pre-auth cap
    si.send_raw(big.clone()).await.unwrap();
    let got = sr.next().await.unwrap().unwrap();
    assert_eq!(got.len(), big.len());
    assert_eq!(&got[..], &big[..]);
}

#[tokio::test]
async fn responder_rejects_oversize_pre_pake_frame() {
    // R-S7 / R-P14b (R-A10 wire-choreography negative): BEFORE keying the responder reads into
    // 128 bytes. An unauthenticated peer that announces a LARGER first
    // frame is rejected at its header (HandshakeError::Io) — the box refuses to allocate or
    // buffer an oversize pre-auth frame, a memory-exhaustion guard against a peer that has
    // not yet proven the password. This is the pre-key twin of
    // `r_s7_large_frame_flows_only_after_keying_raises_the_cap` (which proves the post-key
    // raise to 32 MiB for real video keyframes); together they pin BOTH sides of the cap.
    let (mut si, sr) = viewer_and_responder().await;
    let jr = tokio::spawn(async move {
        let mut sr = sr;
        run_responder(&mut sr, "frame-cap-pw").await
    });
    // The attacker raises ITS OWN cap (a hostile client emits whatever size it likes) and
    // blasts a 5 KiB raw frame on the still-UNKEYED stream — not even a valid CPace step.
    // Encode is uncapped on the wire; the responder must reject at the length prefix.
    si.set_max_packet_length(64 * 1024);
    si.send_raw(vec![0x5au8; 5 * 1024]).await.ok();
    let result = jr.await.unwrap();
    let error = err_of(result);
    assert_eq!(
        error,
        HandshakeError::Io,
        "R-S7/R-P14b: an oversize pre-PAKE frame must abort at the cap, never buffer"
    );
    assert!(!error.is_password_guess());
}

/// A slow link may deliver a message in pieces. A viewer never says more than one thing at a time.
#[tokio::test]
async fn a_message_may_come_in_pieces_but_nothing_may_follow_it() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let step1 = Cpace {
        union: Some(CpaceUnion::Step1(CpaceStep1 {
            sid_a: Bytes::copy_from_slice(&[1u8; 16]),
            ad_a: Bytes::copy_from_slice(b"viewer"),
            ..Default::default()
        })),
        ..Default::default()
    }
    .write_to_bytes()
    .unwrap();
    let mut frame = vec![(step1.len() << 2) as u8];
    frame.extend_from_slice(&step1);

    let (mut viewer, mut server, _) = loopback_sockets().await;
    let responder = tokio::spawn(async move { run_responder(&mut server, "pw").await });
    for byte in &frame {
        viewer.write_all(&[*byte]).await.unwrap();
        tokio::task::yield_now().await;
    }
    let mut answer = [0u8; 1];
    viewer.read_exact(&mut answer).await.unwrap();
    responder.abort();

    let (mut viewer, mut server, _) = loopback_sockets().await;
    frame.push(0);
    viewer.write_all(&frame).await.unwrap();
    let error = err_of(run_responder(&mut server, "pw").await);
    assert_eq!(error, HandshakeError::Protocol);
}

/// R-P14b / R-A10: an unauthenticated peer may declare a valid-sized first
/// frame, send only a fragment, and keep the TCP socket open forever. The
/// stateful codec must retain that incomplete frame, while the responder's
/// bounded WAIT_1 deadline aborts the connection without parsing, keying, or
/// charging the owner's online-guess budget.
#[tokio::test(start_paused = true)]
async fn partial_prekey_frame_times_out_without_key_or_guess_charge() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
    let mut attacker = client.unwrap();
    let (server, _) = accepted.unwrap();

    // BytesCodec's two-byte header is little-endian `(payload_len << 2) | 1`.
    // Declare 64 bytes, deliver only one, and deliberately keep `attacker` open.
    const DECLARED_PAYLOAD_LEN: u16 = 64;
    let header = ((DECLARED_PAYLOAD_LEN << 2) | 1).to_le_bytes();
    attacker.write_all(&header).await.unwrap();
    attacker.write_all(&[0xA5]).await.unwrap();
    attacker.flush().await.unwrap();

    let responder = tokio::spawn(async move {
        let mut stream = server;
        run_responder(&mut stream, "partial-frame-pw").await
        // `stream` drops here, exactly as the production connection owner drops
        // it after the failed authentication future returns.
    });

    let started = tokio::time::Instant::now();
    let result = tokio::time::timeout(std::time::Duration::from_secs(6), responder)
        .await
        .expect("the 5-second responder WAIT_1 deadline must beat the test guard")
        .expect("the responder task must not panic");
    assert_eq!(
        tokio::time::Instant::now().duration_since(started),
        std::time::Duration::from_secs(5),
        "the incomplete frame must remain pending until the bounded WAIT_1 deadline"
    );

    let error = err_of(result);
    assert_eq!(error, HandshakeError::Io);
    assert!(!error.is_password_guess());

    let mut byte = [0u8; 1];
    let read = tokio::time::timeout(std::time::Duration::from_secs(1), attacker.read(&mut byte))
        .await
        .expect("the failed responder must promptly drop its connection")
        .expect("reading the responder's closed connection must not fail");
    assert_eq!(
        read, 0,
        "the failed responder must close the TCP connection"
    );
}

#[tokio::test]
async fn initiator_rejects_oversize_pre_pake_frame() {
    // R-S7 / R-P14b — the CLIENT-SIDE twin of `responder_rejects_oversize_pre_pake_frame`, and the
    // direct analog of the libssh2 CVE-2026-55200 (pre-auth heap overflow) / CVE-2026-55199 (pre-auth
    // resource-exhaustion) threat model: a MALICIOUS HOST attacking a viewer/client PRE-AUTH. libssh2
    // is client-only, so its whole critical surface is "what a hostile server does to you when you
    // dial out" — our fork is BOTH roles, so the viewer's pre-auth read path must be exactly as
    // bulletproof as the host's. The initiator caps frames at 4 KiB (MAX_CPACE_PACKET) BEFORE its
    // first read (cpace.rs:274); a hostile responder that answers step ① with an oversize frame must
    // be rejected at the length prefix (HandshakeError::Io), never buffered — the viewer refuses to
    // allocate for an unauthenticated server. Pins the client half of "bulletproof on BOTH sides".
    let (si, mut sr) = loopback_pair().await;
    let ji = tokio::spawn(async move {
        let mut si = si;
        let result = run_initiator(&mut si, "frame-cap-pw").await;
        (result, si.is_secured())
    });
    // The malicious host raises ITS OWN cap (a hostile server emits whatever size it likes) and,
    // instead of a valid step ②, blasts a 5 KiB raw frame on the still-UNKEYED stream. The
    // initiator's 4 KiB DECODE cap must reject it at the length prefix, before any body allocation.
    sr.set_max_packet_length(64 * 1024);
    sr.send_raw(vec![0x5au8; 5 * 1024]).await.ok(); // 5 KiB > the 4 KiB pre-PAKE cap
    let (result, secured) = ji.await.unwrap();
    let error = err_of(result);
    assert_eq!(
        error,
        HandshakeError::Io,
        "R-S7/R-P14b: a malicious host's oversize (>4 KiB) pre-PAKE frame must abort the viewer at the cap, never buffer"
    );
    assert!(
        !secured,
        "an oversize pre-key frame must not install viewer keys"
    );
    assert!(!error.is_password_guess());
}

#[tokio::test]
async fn wrong_password_aborts_at_confirmation() {
    let (si, sr) = viewer_and_responder().await;
    // Spawn so the responder's abort drops its stream and frees the initiator
    // (EOF) without waiting out the 18 s per-step timeout.
    let jr = tokio::spawn(async move {
        let mut sr = sr;
        run_responder(&mut sr, "the-right-password").await
    });
    let ji = tokio::spawn(async move {
        let mut si = si;
        let result = run_initiator(&mut si, "a-different-password").await;
        (result, si.is_secured())
    });
    // The responder verifies Ta first → the sole online-guess event (R-P14c).
    let responder_error = err_of(jr.await.unwrap());
    assert_eq!(responder_error, HandshakeError::Confirmation);
    assert!(responder_error.is_password_guess());

    let (initiator_result, initiator_secured) = ji.await.unwrap();
    let initiator_error = err_of(initiator_result);
    assert_eq!(
        initiator_error,
        HandshakeError::PeerConfirmationUnavailable,
        "after sending step 3, the initiator must preserve the ambiguous missing-peer-confirmation state"
    );
    assert!(
        !initiator_secured,
        "wrong-password failure must not install initiator keys"
    );
    assert!(!initiator_error.is_password_guess());
}

#[tokio::test]
async fn initiator_eof_before_step2_remains_plain_io() {
    let (si, mut sr) = loopback_pair().await;
    let ji = tokio::spawn(async move {
        let mut si = si;
        let result = run_initiator(&mut si, "early-eof-password").await;
        (result, si.is_secured())
    });

    let step1 = sr
        .next()
        .await
        .expect("the initiator must send step 1")
        .expect("step 1 framing must be valid");
    assert!(!step1.is_empty());
    drop(sr);

    let (result, secured) = ji.await.unwrap();
    let error = err_of(result);
    assert_eq!(
        error,
        HandshakeError::Io,
        "an abort before the peer has received a confirmation attempt is not a credential-replacement signal"
    );
    assert!(!secured, "early EOF must not install initiator keys");
    assert!(!error.is_password_guess());
}

#[tokio::test]
async fn initiator_invalid_step4_tag_remains_confirmation() {
    let (mut initiator, mut proxy_from_initiator) = loopback_pair().await;
    let (mut proxy_to_responder, mut responder) = viewer_and_responder().await;
    let password = "step4-confirmation-password";

    let initiator_future = run_initiator(&mut initiator, password);
    let responder_future = run_responder(&mut responder, password);
    let proxy_future = async {
        let step1 = proxy_from_initiator
            .next()
            .await
            .expect("initiator step 1")
            .expect("valid initiator step 1 framing");
        proxy_to_responder.send_raw(step1.to_vec()).await.unwrap();

        let step2 = proxy_to_responder
            .next()
            .await
            .expect("responder step 2")
            .expect("valid responder step 2 framing");
        proxy_from_initiator.send_raw(step2.to_vec()).await.unwrap();

        let step3 = proxy_from_initiator
            .next()
            .await
            .expect("initiator step 3")
            .expect("valid initiator step 3 framing");
        proxy_to_responder.send_raw(step3.to_vec()).await.unwrap();

        let step4 = proxy_to_responder
            .next()
            .await
            .expect("responder step 4")
            .expect("valid responder step 4 framing");
        let mut step4 = Cpace::parse_from_bytes(&step4).expect("parse responder step 4");
        let Some(CpaceUnion::Step4(step4_body)) = step4.union.as_mut() else {
            panic!("the responder must emit step 4");
        };
        let mut tag = step4_body.tb.to_vec();
        tag[0] ^= 0x80;
        step4_body.tb = Bytes::from(tag);
        proxy_from_initiator.send(&step4).await.unwrap();
    };

    let (initiator_result, responder_result, ()) =
        tokio::join!(initiator_future, responder_future, proxy_future);
    assert!(
        responder_result.is_ok(),
        "the responder must complete before the proxy corrupts its valid step 4"
    );
    let error = err_of(initiator_result);
    assert_eq!(
        error,
        HandshakeError::Confirmation,
        "a received step 4 with a bad tag is a confirmation failure, not the missing-confirmation ambiguity"
    );
    assert!(
        !initiator.is_secured(),
        "an invalid responder confirmation must not install initiator keys"
    );
}

/// The viewer learns whether its password was wrong or none is checked now.
#[tokio::test]
async fn a_refusal_says_why() {
    let pause = Duration::from_millis(29_400);
    for (pause, expected) in [
        (None, HandshakeError::Confirmation),
        (Some(pause), HandshakeError::Paused(30)),
    ] {
        for after_the_proof in [false, true] {
            let (viewer, mut responder) = viewer_and_responder().await;
            let served = async {
                let greeting = receive_greeting(&mut responder).await?;
                if after_the_proof {
                    let challenge = answer_greeting(&mut responder, "another", greeting).await?;
                    let proof = challenge.receive_proof(&mut responder).await?;
                    assert!(challenge.check(proof).err() == Some(HandshakeError::Confirmation));
                }
                send_refusal(&mut responder, pause).await
            };
            // The viewer leaves as soon as it has read the answer, and the responder does not wait.
            let viewed = async { run_initiator(&mut { viewer }, "a password").await };
            let started = std::time::Instant::now();
            let (keyed, served) = tokio::join!(viewed, served);
            assert_eq!(err_of(keyed), expected);
            assert_eq!(served, Ok(()));
            assert!(started.elapsed() < Duration::from_secs(1));
        }
    }
}

/// A viewer shows the ticket of its last session, and the responder sees it before the proof.
#[tokio::test]
async fn a_ticket_comes_back_with_the_next_greeting() {
    const FIRST: Ticket = [1; 48];
    const SECOND: Ticket = [2; 48];
    for (shown, given) in [(None, Some(FIRST)), (Some(FIRST), Some(SECOND)), (Some(SECOND), None)] {
        let (mut viewer, mut responder) = viewer_and_responder().await;
        let served = async {
            let greeting = receive_greeting(&mut responder).await?;
            assert_eq!(greeting.ticket, shown);
            let challenge = answer_greeting(&mut responder, "ticket password", greeting).await?;
            let proof = challenge.receive_proof(&mut responder).await?;
            challenge.check(proof)?.send(&mut responder, given).await
        };
        let (keyed, served) = tokio::join!(
            run_initiator_with_ticket(&mut viewer, "ticket password", shown),
            served,
        );
        let (keys, received) = keyed.unwrap_or_else(|error| panic!("{error:?}"));
        let (served, _) = served.unwrap_or_else(|error| panic!("{error:?}"));
        assert_eq!(received, given);
        assert!(keys.send == served.recv && keys.recv == served.send);
    }
}

#[test]
fn directional_cipher_refuses_identical_keys() {
    // R-A5: the secretbox layer must refuse to engage a single shared key in
    // both directions (the inherited catastrophic reuse). A real handshake never
    // produces this — HKDF's c2s/s2c labels differ — but a keying-mis-wire
    // regression must fail closed.
    let same = pake::DirectionalKeys {
        send: [0x42; 32],
        recv: [0x42; 32],
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = DirectionalCipher::new(&same);
    }));
    assert!(result.is_err(), "R-A5: identical send/recv keys must abort");
}

/// R-T3 (§20): a full writer channel MUST be the liveness signal to DROP the connection (send_raw ->
/// Err), NOT block the caller. The defect a writer task fixes: a back-pressured inline write stalls the
/// `select!` loop, so reads + the liveness timer go unpolled for up to the R-T2 deadline. Here the
/// receiver NEVER reads, so the socket recv buffer + the bounded writer channel fill; post-R-T3 send_raw
/// errors within 2 s (GREEN), pre-R-T3 it blocks past 2 s -> the timeout fires -> `errored` stays false
/// -> RED. (Companion to the FIFO + seal-ordering-under-backpressure tests; the smoke is the integration
/// net.)
#[tokio::test]
async fn r_t3_full_writer_channel_drops_not_blocks() {
    use std::time::Duration;
    let (mut si, mut sr) = viewer_and_responder().await;
    let pw = "r-t3-backpressure";
    let (ri, rr) = tokio::join!(run_initiator(&mut si, pw), run_responder(&mut sr, pw));
    si.set_session_keys(ri.expect("initiator keys"));
    let mut sr = keyed(sr, rr.expect("responder keys"));
    // sr (the controlled host) NEVER reads -> the socket recv buffer fills -> si's writer channel fills.
    let big = vec![0xCDu8; 64 * 1024]; // 64 KiB sealed frames
    let mut errored = false;
    for _ in 0..2000 {
        match tokio::time::timeout(Duration::from_secs(2), si.send_raw(big.clone())).await {
            Ok(Ok(())) => continue, // enqueued (channel not yet full)
            Ok(Err(_)) => {
                errored = true;
                break;
            } // FULL -> connection dropped (the R-T3 liveness signal)
            Err(_) => break, // BLOCKED past 2 s -> pre-R-T3 inline-write behavior -> red
        }
    }
    drop(sr); // keep the receiver (hence the socket) alive through the push loop above
    assert!(
        errored,
        "R-T3: a full writer channel MUST drop the connection (send_raw -> Err), not block the caller"
    );
}

#[tokio::test]
async fn responder_rejects_out_of_order_first_frame() {
    let (si, sr) = viewer_and_responder().await;
    let jr = tokio::spawn(async move {
        let mut sr = sr;
        run_responder(&mut sr, "pw").await
    });
    let mut si = si;
    // Send step ③ as the very first frame, skipping ① (R-P14a violation). Built
    // directly from the public proto types.
    let bogus = Cpace {
        union: Some(CpaceUnion::Step3(CpaceStep3 {
            ya: Bytes::copy_from_slice(&[7u8; 32]),
            ta: Bytes::copy_from_slice(&[9u8; 64]),
            ..Default::default()
        })),
        ..Default::default()
    };
    si.send(&bogus).await.unwrap();
    let result = jr.await.unwrap();
    let error = err_of(result);
    assert_eq!(error, HandshakeError::Protocol);
    assert!(!error.is_password_guess());
    drop(si);
}

/// R-P14a / R-A10: each handshake step is consumed EXACTLY ONCE. After the responder consumes step ①
/// (deriving sid_b/g/yb and moving to WAIT_3, having replied step ②), a SECOND ① MUST abort as a
/// wrong variant for the state — never be re-processed (which would re-derive sid_b / reset the
/// machine and re-open the half-open/duplicate surface). This is the R-A10 "duplicated step (two ①
/// frames)" negative, DISTINCT from the out-of-order case above (a future step before its prerequisite).
#[tokio::test]
async fn responder_rejects_duplicate_first_frame() {
    let (si, sr) = viewer_and_responder().await;
    let jr = tokio::spawn(async move {
        let mut sr = sr;
        run_responder(&mut sr, "pw").await
    });
    let mut si = si;
    let step1 = Cpace {
        union: Some(CpaceUnion::Step1(CpaceStep1 {
            sid_a: Bytes::copy_from_slice(&[1u8; 16]),
            ad_a: Bytes::copy_from_slice(b"viewer"),
            ..Default::default()
        })),
        ..Default::default()
    };
    // The first ① is valid: the responder consumes it, replies step ② (which sits unread in si's
    // buffer), and waits for step ③. The second ① arrives in WAIT_3 — a duplicate/wrong variant.
    si.send(&step1).await.unwrap();
    si.send(&step1).await.unwrap();
    let result = jr.await.unwrap();
    let error = err_of(result);
    assert_eq!(error, HandshakeError::Protocol);
    assert!(!error.is_password_guess());
    drop(si);
}

/// DoS-robustness (unauthenticated, pre-key): every fixed-size handshake field is length-validated via
/// cpace.rs's `exact::<N>` (which returns HandshakeError::Protocol on a length mismatch) BEFORE any
/// `copy_from_slice` into the fixed `sid`/`ya`/`yb`/`ta`/`tb` arrays — so a malformed-LENGTH field on
/// the UNAUTHENTICATED wire is REFUSED, never panicking the responder task. Without `exact::<N>`, a
/// `sid[..16].copy_from_slice(&sid_a)` with `sid_a.len() != 16` would PANIC (Transcript::from_steps) —
/// an unauthenticated panic-DoS any peer could trigger pre-key. The other rejection tests all send
/// VALID-length fields, so this is the only guard on the length-validator itself. The no-panic property
/// is asserted by `jr.await.unwrap()` succeeding (a panic would surface as a JoinError, failing it).
#[tokio::test]
async fn responder_rejects_malformed_length_field() {
    let (si, sr) = viewer_and_responder().await;
    let jr = tokio::spawn(async move {
        let mut sr = sr;
        run_responder(&mut sr, "pw").await
    });
    let mut si = si;
    // step ① with a 15-byte sid_a (NOT the required 16): exact::<16> MUST reject it before the
    // copy_from_slice into sid[..16] that would otherwise panic the task.
    let step1 = Cpace {
        union: Some(CpaceUnion::Step1(CpaceStep1 {
            sid_a: Bytes::copy_from_slice(&[1u8; 15]),
            ad_a: Bytes::copy_from_slice(b"viewer"),
            ..Default::default()
        })),
        ..Default::default()
    };
    si.send(&step1).await.unwrap();
    let result = jr.await.unwrap();
    let error = err_of(result);
    assert_eq!(error, HandshakeError::Protocol);
    assert!(!error.is_password_guess());
    drop(si);
}

/// Component regression for a manually keyed FramedStream write: one underlying TCP read
/// contains more bytes than the payload and excludes the complete canary and its 16-byte runs.
/// Actual relay execution, complete record authentication, capture controls and R-A9 acceptance
/// require separate evidence; these observations do not establish cryptographic indistinguishability.
#[tokio::test]
async fn r_a9_port_forward_relay_bytes_are_ciphertext_on_the_wire() {
    use tokio::io::AsyncReadExt;
    // A keyed sender over loopback TCP; its PEER socket is read RAW (never keyed/decoded) so we observe
    // exactly what crossed the wire. Distinct per-direction keys (R-A5 forbids identical send/recv) — the
    // same DirectionalKeys shape the keying choke installs post-handshake, constructed directly here.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
    let mut si = FramedStream::from(client.unwrap(), addr);
    let (mut wire, _) = accepted.unwrap(); // the peer socket — read RAW below, never keyed/decoded.

    // Engage the session keys exactly as the keying choke does after a confirmed handshake. R-A5 requires
    // a bounded frame cap before keying (the handshake sets MAX_SESSION_PACKET); set a finite one here.
    si.set_max_packet_length(32 * 1024 * 1024);
    si.set_session_keys(pake::DirectionalKeys {
        send: [0x11; 32],
        recv: [0x22; 32],
    });
    assert!(si.is_secured(), "the port-forward relay only ever runs on a keyed stream");

    // A distinctive component-test payload to detect accidental cleartext output.
    const CANARY: &[u8] =
        b"PORTFWD-PLAINTEXT-CANARY-must-never-cross-the-wire-in-the-clear-0123456789";
    // The exact call try_port_forward_loop / run_forward make on the keyed stream — this SEALS.
    si.send_raw(CANARY.to_vec()).await.unwrap();
    // Force the R-T3 writer task to drain the sealed frame all the way to the socket before we read.
    si.flush_writer().await.unwrap();

    // Read what ACTUALLY crossed the wire: the sealed frame (length prefix + nonce-sequenced secretbox).
    let mut on_wire = vec![0u8; 8192];
    let n = tokio::time::timeout(std::time::Duration::from_secs(5), wire.read(&mut on_wire))
        .await
        .expect("wire read did not time out")
        .expect("wire read ok");
    let on_wire = &on_wire[..n];

    // Require nonempty output larger than the canary; this alone does not authenticate a frame.
    assert!(
        n > CANARY.len(),
        "the wire frame ({n} B) must exceed the plaintext ({} B) — framing + AEAD tag overhead",
        CANARY.len()
    );
    // Refuse an exact cleartext canary in the observed bytes.
    assert!(
        !on_wire.windows(CANARY.len()).any(|w| w == CANARY),
        "R-A9 VIOLATION: the port-forward plaintext canary crossed the wire IN THE CLEAR — the tunnel is NOT sealed (a set_raw raw-tunnel regression)"
    );
    // Also refuse a matching 16-byte portion of the canary.
    let window = 16usize.min(CANARY.len());
    assert!(
        !on_wire
            .windows(window)
            .any(|w| CANARY.windows(window).any(|c| c == w)),
        "R-A9 VIOLATION: a {window}-byte plaintext run of the canary appeared on the wire — the seal is broken"
    );
}
